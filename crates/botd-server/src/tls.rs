//! The server's TLS certificate: made once, kept owner-only under the data
//! folder, and served to every TCP connection.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::Path;
use std::sync::Arc;

use botd_protocol::pairing::Fingerprint;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::TlsAcceptor;

use crate::{ServeError, io_error, private_dir};

const KEY: &str = "key.pem";
const CERT: &str = "cert.pem";

/// What a TCP listener serves with.
pub(crate) struct Tls {
    pub(crate) acceptor: TlsAcceptor,
    pub(crate) fingerprint: Fingerprint,
}

/// The certificate and key in `dir`, made there first when there is none.
/// A missing certificate is made again from the key that is there; a new key
/// is made only when there is none. The key file is readable by its owner
/// only, and one that others may read is refused.
pub(crate) fn load_or_create(dir: &Path, name: &str) -> Result<Tls, ServeError> {
    private_dir(dir)?;
    let (key_path, cert_path) = (dir.join(KEY), dir.join(CERT));
    if !key_path.exists() {
        create(&key_path, &cert_path, name, None)?;
    }
    let mode = fs::metadata(&key_path)
        .map_err(io_error(format!("reading {}", key_path.display())))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(ServeError::Io {
            what: format!("{} may be read by others", key_path.display()),
            error: std::io::Error::other("make it readable by its owner only (chmod 600)"),
        });
    }
    let bad = |path: &Path| {
        let shown = path.display().to_string();
        move |e: rustls::pki_types::pem::Error| ServeError::Io {
            what: format!("reading {shown}"),
            error: std::io::Error::other(e.to_string()),
        }
    };
    if !cert_path.exists() {
        let pem = fs::read_to_string(&key_path)
            .map_err(io_error(format!("reading {}", key_path.display())))?;
        create(&key_path, &cert_path, name, Some(&pem))?;
    }
    let cert = CertificateDer::from_pem_file(&cert_path).map_err(bad(&cert_path))?;
    let key = PrivateKeyDer::from_pem_file(&key_path).map_err(bad(&key_path))?;
    let fingerprint = Fingerprint::of(&cert);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .and_then(|b| b.with_no_client_auth().with_single_cert(vec![cert], key))
        .map_err(|e| ServeError::Io {
            what: format!("the TLS certificate in {}", dir.display()),
            error: std::io::Error::other(e.to_string()),
        })?;
    Ok(Tls {
        acceptor: TlsAcceptor::from(Arc::new(config)),
        fingerprint,
    })
}

/// Makes a self-signed certificate for `name`, signed by the key in `key`,
/// or by a new key written first and owner-only. A client pins the
/// certificate, so its name and dates are not checked.
fn create(
    key_path: &Path,
    cert_path: &Path,
    name: &str,
    key: Option<&str>,
) -> Result<(), ServeError> {
    let failed = |e: rcgen::Error| ServeError::Io {
        what: "making the server's TLS certificate".to_owned(),
        error: std::io::Error::other(e.to_string()),
    };
    let signing_key = if let Some(pem) = key {
        rcgen::KeyPair::from_pem(pem).map_err(failed)?
    } else {
        let made = rcgen::KeyPair::generate().map_err(failed)?;
        write(key_path, made.serialize_pem().as_bytes(), 0o600)?;
        made
    };
    let cert = rcgen::CertificateParams::new(vec![name.to_owned()])
        .and_then(|params| params.self_signed(&signing_key))
        .map_err(failed)?;
    write(cert_path, cert.pem().as_bytes(), 0o644)?;
    tracing::info!(cert = %cert_path.display(), "made the server's TLS certificate");
    Ok(())
}

/// Sync the directory entry separately from the replaced file. Use
/// POSIX fsync on the directory descriptor, including on macOS.
pub(crate) fn sync_parent(path: &Path) -> std::io::Result<()> {
    use rustix::fs::{Mode, OFlags, fsync, open};

    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let dir = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let fd = open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(fsync(fd)?)
}

/// Replaces `path` whole with `bytes`, created with `mode`. Return immediately
/// after rename so callers can distinguish a later directory sync failure
/// from an error before installation.
pub(crate) fn write(path: &Path, bytes: &[u8], mode: u32) -> Result<(), ServeError> {
    let temporary = path.with_extension("tmp");
    let _ = fs::remove_file(&temporary);
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.map_err(io_error(format!("writing {}", path.display())))
}
