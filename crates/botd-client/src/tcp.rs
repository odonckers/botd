//! The TCP route: TLS to a server whose certificate the client pinned when
//! it paired, and pairing itself. See `docs/specs/wire/tcp.md`.

use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use botd_protocol::codec::{self, Decoded};
use botd_protocol::pairing::{self, Fingerprint, Side};
use botd_protocol::{
    ClientFrame, ClientHello, DeviceToken, ErrorCode, PROTOCOL_VERSION, PairRequest, Role,
    ServerFrame,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::ConnectError;
use crate::credentials::Credential;

/// How long a TCP connection and its TLS handshake may take.
const CONNECT: Duration = Duration::from_secs(10);

/// A server's TCP listener, with what pairing left for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TcpRoute {
    /// `host:port`.
    pub address: String,
    /// The certificate pinned at pairing.
    pub fingerprint: Fingerprint,
    pub token: DeviceToken,
}

/// The server presented a certificate other than the pinned one. Nothing
/// was sent to it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CertificateChanged {
    pub pinned: Fingerprint,
    pub presented: Fingerprint,
}

impl fmt::Display for CertificateChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the server's certificate changed: pinned {}, presented {}; nothing was sent to it. \
             If you made the server a new certificate, pair again with `botd host add`",
            self.pinned, self.presented
        )
    }
}

impl std::error::Error for CertificateChanged {}

/// Accepts the one certificate it was told to, or with none any, and
/// records what it saw. The handshake signature is still checked, so the
/// server holds the key of the certificate it presented.
#[derive(Debug)]
struct Pinned {
    pin: Option<Fingerprint>,
    seen: Mutex<Option<Fingerprint>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let presented = Fingerprint::of(end_entity);
        *self.seen.lock().unwrap_or_else(PoisonError::into_inner) = Some(presented);
        match self.pin {
            Some(pin) if pin != presented => Err(rustls::Error::General(
                "the certificate is not the pinned one".to_owned(),
            )),
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Opens TLS 1.3 to `address`. With `pin`, a server whose certificate
/// differs fails with an [`io::Error`] that holds [`CertificateChanged`],
/// before anything is sent. Answers the fingerprint the server presented.
pub(crate) async fn connect(
    address: &str,
    pin: Option<Fingerprint>,
) -> io::Result<(TlsStream<TcpStream>, Fingerprint)> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = Arc::new(Pinned {
        pin,
        seen: Mutex::new(None),
        provider: Arc::clone(&provider),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::clone(&verifier) as Arc<dyn ServerCertVerifier>)
        .with_no_client_auth();
    let host = address
        .rsplit_once(':')
        .map_or(address, |(host, _)| host)
        .trim_start_matches('[')
        .trim_end_matches(']');
    let name = ServerName::try_from(host.to_owned())
        .unwrap_or_else(|_| ServerName::try_from("botd").expect("a valid name"));
    let tcp = timeout(CONNECT, TcpStream::connect(address))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the connection timed out"))??;
    let _ = tcp.set_nodelay(true);
    let handshake = timeout(
        CONNECT,
        TlsConnector::from(Arc::new(config)).connect(name, tcp),
    )
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "the TLS handshake timed out"))?;
    let seen = *verifier.seen.lock().unwrap_or_else(PoisonError::into_inner);
    match (handshake, pin, seen) {
        (_, Some(pinned), Some(presented)) if pinned != presented => {
            Err(io::Error::other(CertificateChanged { pinned, presented }))
        }
        (Ok(stream), _, Some(presented)) => Ok((stream, presented)),
        (Ok(_), _, None) => Err(io::Error::other("the server presented no certificate")),
        (Err(e), _, _) => Err(e),
    }
}

/// What pairing with a host gave.
#[derive(Clone, Debug)]
pub struct PairedHost {
    pub credential: Credential,
    /// The name the server gave in its hello.
    pub server: String,
    pub role: Role,
}

/// Pairs with the server at `address` with a one-time `code`, as the
/// pairing URI gives them. With `fingerprint`, a server that presents
/// another certificate is refused before anything is sent. `device` is the
/// name this device would like, `client` its name and version.
pub async fn pair(
    address: &str,
    code: &str,
    fingerprint: Option<Fingerprint>,
    device: Option<&str>,
    client: &str,
) -> Result<PairedHost, ConnectError> {
    let failed = |message: String| ConnectError::PairingFailed { message };
    let code = pairing::normalize_code(code)
        .ok_or_else(|| failed(format!("`{code}` is not a pairing code")))?;
    let (mut stream, presented) = connect(address, fingerprint).await.map_err(|e| {
        match certificate_changed(&e) {
            Some(changed) => ConnectError::PairingFailed {
                message: format!(
                    "the server at {address} presented the certificate {}, not the {} the pairing \
                     code names; nothing was sent to it",
                    changed.presented, changed.pinned
                ),
            },
            None => ConnectError::Unreachable {
                reason: format!("{address}: {e}"),
            },
        }
    })?;
    let hello = ClientFrame::Hello(ClientHello {
        protocol: PROTOCOL_VERSION,
        client: client.to_owned(),
        token: None,
        pair: Some(PairRequest {
            proof: pairing::proof(&code, &presented, Side::Client),
            name: device.map(str::to_owned),
        }),
    });
    let unreachable = |e: &dyn fmt::Display| ConnectError::Unreachable {
        reason: format!("{address}: {e}"),
    };
    codec::write(&mut stream, &hello)
        .await
        .map_err(|e| unreachable(&e))?;
    loop {
        let frame = timeout(
            Duration::from_secs(30),
            codec::read::<ServerFrame>(&mut stream),
        )
        .await
        .map_err(|_| unreachable(&"the server did not answer"))?
        .map_err(|e| unreachable(&e))?;
        match frame {
            Some(Decoded::Frame(ServerFrame::Hello(hello))) => {
                let paired = hello
                    .paired
                    .ok_or_else(|| failed("the server did not pair this device".to_owned()))?;
                if !pairing::verify(&code, &presented, Side::Server, &paired.proof) {
                    return Err(failed(
                        "the server could not prove it knows the code: it is not the server that \
                         made it"
                            .to_owned(),
                    ));
                }
                return Ok(PairedHost {
                    credential: Credential {
                        fingerprint: presented,
                        token: paired.token,
                        device: paired.device,
                    },
                    server: hello.server,
                    role: hello.role,
                });
            }
            Some(Decoded::Frame(ServerFrame::Error(e))) => {
                return Err(match e.code {
                    ErrorCode::InvalidCode => failed(e.message),
                    code => ConnectError::Refused {
                        code,
                        message: e.message,
                    },
                });
            }
            Some(_) => {}
            None => return Err(unreachable(&"the server closed the connection")),
        }
    }
}

/// The certificate change an error from [`connect`] holds, if it is one.
pub(crate) fn certificate_changed(e: &io::Error) -> Option<CertificateChanged> {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<CertificateChanged>())
        .copied()
}
