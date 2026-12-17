//! Attachment files: content-addressed, atomic, owner-only.

use std::io::Read;

use botd_domain::ContentHash;
use botd_store::Attachments;

fn read_all(attachments: &Attachments, hash: &ContentHash) -> Vec<u8> {
    let mut bytes = Vec::new();
    attachments
        .open_file(hash)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

#[test]
fn put_returns_the_sha256_and_get_returns_the_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let attachments = Attachments::open(dir.path().join("attachments")).unwrap();
    let hash = attachments.put(&b"hello"[..]).unwrap();
    assert_eq!(
        hash.to_string(),
        "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        "the hash an event stores"
    );
    assert!(
        dir.path()
            .join("attachments")
            .join("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
            .is_file(),
        "the file is named by the digest's hex"
    );
    assert_eq!(read_all(&attachments, &hash), b"hello");
    assert_eq!(attachments.put(&b"hello"[..]).unwrap(), hash);

    let big = vec![7_u8; 300_000];
    let big_hash = attachments.put(&big[..]).unwrap();
    assert_eq!(read_all(&attachments, &big_hash), big);
}

#[test]
fn a_hash_with_no_file_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let attachments = Attachments::open(dir.path()).unwrap();
    let missing = ContentHash::from_sha256([0; 32]);
    assert_eq!(
        attachments.open_file(&missing).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}

#[test]
fn a_failed_put_leaves_no_file_and_leftovers_are_removed_at_open() {
    struct Failing;
    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk on fire"))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let attachments = Attachments::open(dir.path()).unwrap();
    assert!(attachments.put(Failing).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    std::fs::write(dir.path().join(".tmp-left-by-a-crash"), b"partial").unwrap();
    Attachments::open(dir.path()).unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn attachments_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("attachments");
    let attachments = Attachments::open(&folder).unwrap();
    let hash = attachments.put(&b"secret"[..]).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&folder), 0o700);
    assert_eq!(mode(&folder.join(hash.hex())), 0o600);
}

#[test]
fn a_file_that_no_longer_matches_its_hash_cannot_be_opened() {
    let dir = tempfile::tempdir().unwrap();
    let attachments = Attachments::open(dir.path()).unwrap();
    let hash = attachments.put(&b"the original"[..]).unwrap();
    std::fs::write(dir.path().join(hash.hex()), b"the replaced").unwrap();
    let err = attachments.open_file(&hash).unwrap_err();
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::InvalidData,
        "refused before a byte is read"
    );
}

#[cfg(unix)]
#[test]
fn an_existing_folder_is_made_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("attachments");
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    Attachments::open(&folder).unwrap();
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}
