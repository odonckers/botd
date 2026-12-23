//! Offline owner operations. Never send the transfer file over an
//! unauthenticated channel. None of these operations grants task access.
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use botd_domain::DaemonName;
use botd_domain::federation::Authority;
use rustix::fs::{AtFlags, Dir, Mode, OFlags, mkdirat, open, openat, statat};
use rustls::pki_types::ServerName;
use uuid::Uuid;

use super::transport::{Remote, fingerprint};
use super::{Binding, Registry, Version, invalid, private, profile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Sender,
    Receiver,
}

fn check_directory(root: &File) -> io::Result<()> {
    private(root, true)?;
    if root.metadata()?.mode() & 0o7777 != 0o700 {
        return Err(invalid("peer directory requires mode 0700"));
    }
    Ok(())
}

fn create(root: &File, name: &str) -> io::Result<File> {
    let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = File::from(openat(root, name, flags, Mode::RUSR | Mode::WUSR)?);
    private(&file, false)?;
    if file.metadata()?.mode() & 0o7777 != 0o600 {
        return Err(invalid("peer files require mode 0600"));
    }
    Ok(file)
}

fn write(mut file: File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

/// Create a new identity in an empty, owner-only directory. A partial
/// initialization must be inspected by the owner, never overwritten.
pub fn initialize(directory: &Path, name: DaemonName, role: Role) -> io::Result<Authority> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW;
    let root = File::from(open(directory, flags, Mode::empty())?);
    check_directory(&root)?;
    root.try_lock()?;
    for entry in Dir::read_from(&root)? {
        if !matches!(entry?.file_name().to_bytes(), b"." | b"..") {
            return Err(invalid("peer directory must be empty"));
        }
    }
    let (cert, key, child) = match role {
        Role::Sender => ("sender.der", "sender.pk8", "outbox"),
        Role::Receiver => {
            ServerName::try_from(name.as_str())
                .map_err(|_| invalid("invalid receiver TLS name"))?;
            ("receiver.der", "receiver.pk8", "decisions")
        }
    };
    let pair = rcgen::generate_simple_self_signed(vec![name.as_str().to_owned()])
        .map_err(|_| invalid("cannot generate a peer identity"))?;
    let authority = Authority {
        issuer: Uuid::now_v7(),
        name,
        key_fingerprint: fingerprint(pair.cert.der())?,
    };
    let binding = serde_json::to_vec(&Binding::from(&authority))?;
    mkdirat(&root, child, Mode::RWXU)?;
    let subdir = File::from(openat(&root, child, flags, Mode::empty())?);
    check_directory(&subdir)?;
    subdir.sync_all()?;
    write(create(&root, key)?, &pair.signing_key.serialize_der())?;
    write(create(&root, cert)?, pair.cert.der().as_ref())?;
    write(create(&root, "identity.json")?, &binding)?;
    root.sync_all()?;
    Ok(authority)
}

pub(super) fn registry(directory: &Path, expected: &Authority) -> io::Result<Registry> {
    let links = Registry::open(directory, expected)?;
    check_directory(&links.directory)?;
    let bytes = profile::read(&links.directory, "identity.json")?;
    let binding: Binding =
        serde_json::from_slice(&bytes).map_err(|_| invalid("invalid peer identity"))?;
    if binding != links.state.local || !binding.valid() || serde_json::to_vec(&binding)? != bytes {
        return Err(invalid("wrong peer identity"));
    }
    Ok(links)
}

/// The sender leaf is public. Its independently verified pin, not the
/// location of the imported file, identifies the sender.
fn certificate(path: &Path, sender: &Authority) -> io::Result<Vec<u8>> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(open(path, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(invalid("expected a regular sender certificate file"));
    }
    let mut bytes = Vec::new();
    file.take(super::LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > super::LIMIT {
        return Err(invalid("oversized sender certificate"));
    }
    Remote::new(sender.clone(), bytes.clone().into())
        .map_err(|_| invalid("sender certificate does not match the approved identity"))?;
    Ok(bytes)
}

/// Enroll one verified sender without grants. Transfer the 32-byte token
/// separately, over an authenticated channel. Never display or log it.
pub fn enroll(
    directory: &Path,
    expected: &Authority,
    sender: &Authority,
    sender_cert: &Path,
) -> io::Result<Version> {
    let mut links = registry(directory, expected)?;
    let root = &links.directory;
    if !links.state.records.is_empty() || links.state.local.overlaps(&Binding::from(sender)) {
        return Err(invalid(
            "receiver already enrolled or sender overlaps receiver",
        ));
    }
    profile::endpoint(root, &links.state.local)?;
    let bytes = certificate(sender_cert, sender)?;
    // Preflight both names before changing anything. Exclusive creation
    // remains authoritative if a name appears after this check.
    for target in ["sender.der", "transfer.token"] {
        match statat(root, target, AtFlags::SYMLINK_NOFOLLOW) {
            Err(rustix::io::Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        }
    }
    let transfer = create(root, "transfer.token")?;
    write(create(root, "sender.der")?, &bytes)?;
    root.sync_all()?;
    let token = links.enroll(sender)?;
    let version = links
        .version(sender)
        .ok_or_else(|| invalid("missing peer enrollment"))?;
    if let Err(error) = write(transfer, token.expose()) {
        // No token was reported as ready. Retire this exact enrollment.
        links.revoke(sender, version)?;
        return Err(error);
    }
    links.directory.sync_all()?;
    Ok(version)
}

/// Remove only the exact binding the owner reviewed. The local private
/// key need not be usable to retire an enrollment.
pub fn revoke(
    directory: &Path,
    expected: &Authority,
    sender: &Authority,
    version: Version,
) -> io::Result<()> {
    registry(directory, expected)?.revoke(sender, version)
}
