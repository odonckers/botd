//! Owner-managed peer identities and the initial, grant-free link.
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use botd_domain::{DaemonName, federation::Authority};
use botd_server::links::Registry;
use botd_server::links::enrollment::{Role, enroll, initialize, revoke};
use botd_server::links::transport::fingerprint;
use rustls::pki_types::CertificateDer;
use tempfile::TempDir;

fn private_dir() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn identity(name: &str, role: Role) -> (TempDir, Authority) {
    let dir = private_dir();
    let name = DaemonName::new(name).unwrap();
    let authority = initialize(dir.path(), name.clone(), role).unwrap();
    assert_eq!(authority.name, name);
    assert!(!authority.issuer.is_nil());
    (dir, authority)
}

fn private_file(path: &Path) -> Vec<u8> {
    let meta = fs::symlink_metadata(path).unwrap();
    assert!(meta.is_file());
    assert_eq!(
        meta.permissions().mode() & 0o7777,
        0o600,
        "{}",
        path.display()
    );
    let bytes = fs::read(path).unwrap();
    assert_ne!(bytes.len(), 0);
    bytes
}

#[test]
fn initialization_requires_an_empty_private_directory_and_preserves_existing_keys() {
    let dir = private_dir();
    let name = DaemonName::new("mac").unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o750)).unwrap();
    assert!(initialize(dir.path(), name.clone(), Role::Sender).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(dir.path().join("unrelated"), b"keep").unwrap();
    assert!(initialize(dir.path(), name, Role::Sender).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    for (role, stem, subdir) in [
        (Role::Sender, "sender", "outbox"),
        (Role::Receiver, "receiver", "decisions"),
    ] {
        let (home, authority) = identity(stem, role);
        let root = home.path();
        let folder = fs::symlink_metadata(root.join(subdir)).unwrap();
        assert!(folder.is_dir());
        assert_eq!(folder.permissions().mode() & 0o7777, 0o700);
        let manifest = root.join("identity.json");
        let cert = root.join(format!("{stem}.der"));
        let key = root.join(format!("{stem}.pk8"));
        let original = private_file(&manifest);
        let leaf = private_file(&cert);
        let secret = private_file(&key);
        assert_eq!(
            fingerprint(&CertificateDer::from(leaf.as_slice())).unwrap(),
            authority.key_fingerprint
        );
        assert!(initialize(root, authority.name, Role::Sender).is_err());
        assert_eq!(private_file(&manifest), original);
        assert_eq!(private_file(&cert), leaf);
        assert!(private_file(&key) == secret, "private key changed");
    }
}

#[test]
fn a_pin_mismatch_leaves_the_receiver_unenrolled() {
    let (mac, sender) = identity("mac", Role::Sender);
    let (nas, receiver) = identity("nas", Role::Receiver);
    let cert = mac.path().join("sender.der");
    let root = nas.path();
    let before = fs::read(root.join("links.json")).ok();
    let mut wrong = sender.clone();
    wrong.key_fingerprint[0] ^= 1;
    assert!(enroll(root, &receiver, &wrong, &cert).is_err());
    let mut other = receiver.clone();
    other.key_fingerprint[0] ^= 1;
    assert!(enroll(root, &other, &sender, &cert).is_err());
    assert_eq!(fs::read(root.join("links.json")).ok(), before);
    assert!(!root.join("transfer.token").exists());
    assert!(!root.join("sender.der").exists());
    let registry = Registry::open(root, &receiver).unwrap();
    assert!(registry.version(&sender).is_none());
    assert!(registry.version(&wrong).is_none());
}

#[test]
fn enrollment_never_replaces_unclaimed_transfer_files() {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;

    let (mac, sender) = identity("mac", Role::Sender);
    let cert = mac.path().join("sender.der");
    for name in ["transfer.token", "sender.der"] {
        let (nas, receiver) = identity("nas", Role::Receiver);
        let root = nas.path();
        let existing = root.join(name);
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&existing)
            .unwrap()
            .write_all(&[7; 32])
            .unwrap();
        assert!(enroll(root, &receiver, &sender, &cert).is_err());
        assert!(private_file(&existing) == [7; 32], "{name} was overwritten");
        let registry = Registry::open(root, &receiver).unwrap();
        assert!(registry.version(&sender).is_none());
    }
}

#[test]
fn enrollment_authenticates_without_grants_and_only_current_revocation_survives_reopen() {
    let (mac, sender) = identity("mac", Role::Sender);
    let (nas, receiver) = identity("nas", Role::Receiver);
    let cert = mac.path().join("sender.der");
    let root = nas.path();
    let initial = enroll(root, &receiver, &sender, &cert).unwrap();
    let transfer = root.join("transfer.token");
    let token: [u8; 32] = private_file(&transfer).as_slice().try_into().unwrap();
    assert!(token != [0; 32]);
    let copied = root.join("sender.der");
    assert_eq!(private_file(&copied), fs::read(&cert).unwrap());
    let registry_file = root.join("links.json");
    let before = private_file(&registry_file);
    assert!(enroll(root, &receiver, &sender, &cert).is_err());
    assert!(private_file(&transfer) == token, "transfer token changed");
    assert_eq!(private_file(&copied), fs::read(&cert).unwrap());
    assert_eq!(private_file(&registry_file), before);

    let current = {
        let mut registry = Registry::open(root, &receiver).unwrap();
        let (version, grants) = registry.grants(&sender).unwrap();
        assert_eq!(version, initial);
        assert!(grants.is_empty());
        assert!(registry.authenticate(&sender, &token).is_some());
        registry.replace_grants(&sender, initial, vec![]).unwrap()
    };
    assert!(revoke(root, &receiver, &sender, initial).is_err());
    {
        let registry = Registry::open(root, &receiver).unwrap();
        assert_eq!(registry.version(&sender), Some(current));
        assert!(registry.authenticate(&sender, &token).is_some());
    }
    revoke(root, &receiver, &sender, current).unwrap();
    let registry = Registry::open(root, &receiver).unwrap();
    assert!(registry.version(&sender).is_none());
    assert!(registry.authenticate(&sender, &token).is_none());
}
