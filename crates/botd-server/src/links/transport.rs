//! Direct peer TLS. The owner supplies both endpoints' identities in advance.
//! The caller supplies a connected socket and enforces connection limits.

use std::io;
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Duration;

use botd_domain::federation::Authority;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::{ParsedCertificate, WebPkiClientVerifier};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector, client, server};

use super::{Binding, Registry, Session};
mod handoff;
mod ingress;
mod result;
pub use handoff::WorkerMode;
pub(super) use handoff::now;
pub use handoff::{Handoff, Incoming, Pending, PreparedReply, Review, WorkerReview};
pub use ingress::{Ingress, ReceiptEvent, WorkerDesk};

const PROTOCOL: &[u8] = b"botd-peer/1";
const DEADLINE: Duration = Duration::from_secs(10);
const ID_SIZE: usize = 16 + 1 + 64;

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "peer authentication refused",
    )
}

// Registry writes may sync to disk. Yield to the runtime while waiting
// and keep the handshake deadline in force. Never hold a guard across I/O.
async fn inspect<T>(
    registry: &Mutex<Registry>,
    read: impl FnOnce(&Registry) -> io::Result<T>,
) -> io::Result<T> {
    loop {
        match registry.try_lock() {
            Ok(guard) => return read(&guard),
            Err(TryLockError::Poisoned(_)) => return Err(refused()),
            Err(TryLockError::WouldBlock) => {}
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The pin for a trusted, separately provisioned peer certificate.
pub fn fingerprint(cert: &CertificateDer<'_>) -> io::Result<[u8; 32]> {
    let parsed = ParsedCertificate::try_from(cert).map_err(io::Error::other)?;
    Ok(Sha256::digest(parsed.subject_public_key_info().as_ref()).into())
}

/// A previously enrolled remote authority and its single trust anchor.
pub struct Remote {
    authority: Authority,
    cert: CertificateDer<'static>,
}

impl Remote {
    pub fn new(authority: Authority, cert: CertificateDer<'static>) -> io::Result<Self> {
        if !Binding::from(&authority).valid() || fingerprint(&cert)? != authority.key_fingerprint {
            return Err(refused());
        }
        Ok(Self { authority, cert })
    }

    fn roots(&self) -> io::Result<RootCertStore> {
        let mut roots = RootCertStore::empty();
        roots.add(self.cert.clone()).map_err(io::Error::other)?;
        Ok(roots)
    }

    fn check(
        &self,
        protocol: Option<&[u8]>,
        chain: Option<&[CertificateDer<'_>]>,
    ) -> io::Result<()> {
        let leaf = chain.and_then(|certs| certs.first()).ok_or_else(refused)?;
        if protocol != Some(PROTOCOL) || fingerprint(leaf)? != self.authority.key_fingerprint {
            return Err(refused());
        }
        Ok(())
    }
}

fn identity(authority: &Authority) -> [u8; ID_SIZE] {
    let mut record = [0; ID_SIZE];
    record[..16].copy_from_slice(authority.issuer.as_bytes());
    let name = authority.name.as_str().as_bytes();
    record[16] = u8::try_from(name.len()).expect("daemon names have at most 64 bytes");
    record[17..17 + name.len()].copy_from_slice(name);
    record
}

/// Local peer identity. Keep its key separate from the device listener's.
pub struct Endpoint {
    pub(super) guard: Option<Box<super::sender::dispatch::Guard>>,
    local: Remote,
    key: PrivateKeyDer<'static>,
}

impl Endpoint {
    pub fn new(
        authority: Authority,
        cert: CertificateDer<'static>,
        key: PrivateKeyDer<'static>,
    ) -> io::Result<Self> {
        Ok(Self {
            guard: None,
            local: Remote::new(authority, cert)?,
            key,
        })
    }

    async fn identify<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: &mut S,
        remote: &Remote,
    ) -> io::Result<()> {
        stream.write_all(&identity(&self.local.authority)).await?;
        stream.flush().await?;
        let mut claimed = [0; ID_SIZE];
        stream.read_exact(&mut claimed).await?;
        if claimed != identity(&remote.authority) {
            return Err(refused());
        }
        Ok(())
    }

    /// Authenticate the receiving daemon before sending its issued credential.
    pub async fn connect(
        &self,
        socket: TcpStream,
        receiver: &Remote,
        token: &[u8; 32],
    ) -> io::Result<client::TlsStream<TcpStream>> {
        timeout(DEADLINE, async {
            if Binding::from(&self.local.authority).overlaps(&Binding::from(&receiver.authority)) {
                return Err(refused());
            }
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let mut config = ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(io::Error::other)?
                .with_root_certificates(receiver.roots()?)
                .with_client_auth_cert(vec![self.local.cert.clone()], self.key.clone_key())
                .map_err(io::Error::other)?;
            config.alpn_protocols = vec![PROTOCOL.to_vec()];
            config.resumption = rustls::client::Resumption::disabled();
            let name = ServerName::try_from(receiver.authority.name.as_str().to_owned())
                .map_err(io::Error::other)?;
            let mut stream = TlsConnector::from(Arc::new(config))
                .connect(name, socket)
                .await?;
            let (_, connection) = stream.get_ref();
            receiver.check(connection.alpn_protocol(), connection.peer_certificates())?;
            self.identify(&mut stream, receiver).await?;
            stream.write_all(token).await?;
            stream.flush().await?;
            if stream.read_u8().await? != 1 {
                return Err(refused());
            }
            Ok(stream)
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }

    /// Authenticate the caller. Keep the session with this connection and
    /// recheck it in `Registry::receive` before each commit.
    pub async fn accept(
        &self,
        socket: TcpStream,
        sender: &Remote,
        registry: &Mutex<Registry>,
    ) -> io::Result<(server::TlsStream<TcpStream>, Session)> {
        timeout(DEADLINE, async {
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let verifier = WebPkiClientVerifier::builder_with_provider(
                Arc::new(sender.roots()?),
                provider.clone(),
            )
            .build()
            .map_err(io::Error::other)?;
            let mut config = ServerConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(io::Error::other)?
                .with_client_cert_verifier(verifier)
                .with_single_cert(vec![self.local.cert.clone()], self.key.clone_key())
                .map_err(io::Error::other)?;
            config.alpn_protocols = vec![PROTOCOL.to_vec()];
            config.send_tls13_tickets = 0;
            let mut stream = TlsAcceptor::from(Arc::new(config)).accept(socket).await?;
            let (_, connection) = stream.get_ref();
            sender.check(connection.alpn_protocol(), connection.peer_certificates())?;
            inspect(registry, |links| {
                if links.state.local != Binding::from(&self.local.authority)
                    || links.version(&sender.authority).is_none()
                {
                    return Err(refused());
                }
                Ok(())
            })
            .await?;
            self.identify(&mut stream, sender).await?;
            let mut token = [0; 32];
            stream.read_exact(&mut token).await?;
            let session = inspect(registry, |state| {
                if state.state.local != Binding::from(&self.local.authority) {
                    return Err(refused());
                }
                state
                    .authenticate(&sender.authority, &token)
                    .ok_or_else(refused)
            })
            .await?;
            stream.write_u8(1).await?;
            stream.flush().await?;
            inspect(registry, |links| {
                links.current(&session).then_some(()).ok_or_else(refused)
            })
            .await?;
            Ok((stream, session))
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }
}
