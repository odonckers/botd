use botd_domain::{DaemonName, federation::Authority};
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use tempfile::TempDir;
use uuid::Uuid;

pub(super) fn authority(name: &str, id: u8) -> Authority {
    Authority {
        issuer: Uuid::from_u128(u128::from(id)),
        name: DaemonName::new(name).unwrap(),
        key_fingerprint: [id; 32],
    }
}

pub(super) fn directory() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}
