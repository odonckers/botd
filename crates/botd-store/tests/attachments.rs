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

#[test]
fn a_folder_is_copied_whole_without_touching_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("live");
    let live = Attachments::open(&source).unwrap();
    let small = live.put(&b"hello"[..]).unwrap();
    let big = live.put(&vec![7_u8; 300_000][..]).unwrap();
    // A write in progress on the running server: not a file yet.
    std::fs::write(source.join(".tmp-in-flight"), b"half").unwrap();

    let copy = Attachments::open(dir.path().join("copy")).unwrap();
    let copied = copy.import_from(&source).unwrap();
    assert_eq!((copied.files, copied.bytes), (2, 300_005));
    assert_eq!(read_all(&copy, &small), b"hello");
    assert_eq!(read_all(&copy, &big).len(), 300_000);
    assert!(!dir.path().join("copy/.tmp-in-flight").exists());
    assert_eq!(
        std::fs::read(source.join(".tmp-in-flight")).unwrap(),
        b"half",
        "the source's temporary file is the server's, and is left"
    );

    // Again changes nothing, and a folder that is not there holds nothing.
    assert_eq!(copy.import_from(&source).unwrap(), copied);
    assert_eq!(copied.skipped, Vec::<String>::new());
    let nothing = copy.import_from(&dir.path().join("missing")).unwrap();
    assert_eq!((nothing.files, nothing.bytes), (0, 0));
}

#[test]
fn a_file_that_is_not_its_name_is_not_copied_silently() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("live");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("0".repeat(64)), b"not the bytes of that hash").unwrap();

    let copy = Attachments::open(dir.path().join("copy")).unwrap();
    let error = copy.import_from(&source).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(error.to_string().contains(&"0".repeat(64)), "{error}");
}

#[test]
fn a_name_that_is_not_a_hash_is_left_out_and_named() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("live");
    let live = Attachments::open(&source).unwrap();
    live.put(&b"kept"[..]).unwrap();
    std::fs::write(source.join("notes.txt"), b"not an attachment").unwrap();
    // Upper case is not how a hash is written.
    std::fs::write(source.join("A".repeat(64)), b"nor this").unwrap();

    let copy = Attachments::open(dir.path().join("copy")).unwrap();
    let copied = copy.import_from(&source).unwrap();
    assert_eq!(copied.files, 1);
    let mut skipped = copied.skipped.clone();
    skipped.sort();
    assert_eq!(skipped, ["A".repeat(64), "notes.txt".to_owned()]);
    assert_eq!(
        std::fs::read_dir(dir.path().join("copy")).unwrap().count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn a_file_the_folder_already_has_is_not_written_again() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("live");
    let live = Attachments::open(&source).unwrap();
    let hash = live.put(&b"same bytes"[..]).unwrap();
    let copy = Attachments::open(dir.path().join("copy")).unwrap();
    copy.import_from(&source).unwrap();
    let file = dir.path().join("copy").join(hash.hex());
    let before = std::fs::metadata(&file).unwrap();

    let again = copy.import_from(&source).unwrap();
    assert_eq!((again.files, again.bytes), (1, 10));
    let after = std::fs::metadata(&file).unwrap();
    assert_eq!(
        (before.ino(), before.mtime_nsec()),
        (after.ino(), after.mtime_nsec()),
        "the file was written again"
    );
}
