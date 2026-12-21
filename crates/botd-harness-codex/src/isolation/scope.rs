//! A capability for the synthetic sample only. Seeding pins its descriptor
//! before approval. A decision gates reading, never an open of a supplied path.
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{FileExt, MetadataExt, PermissionsExt},
};
use tempfile::TempDir;

pub(crate) struct Scope {
    project: TempDir,
    sample: File,
    reads: usize,
}

impl Scope {
    pub(crate) fn new() -> io::Result<Self> {
        let project = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/private/tmp")?;
        let mut sample = File::create_new(project.path().join("sample"))?;
        sample.write_all(b"original")?;
        Ok(Self {
            project,
            sample,
            reads: 0,
        })
    }

    pub(crate) fn reads(&self) -> usize {
        self.reads
    }

    pub(crate) fn read(&mut self, path: &str) -> io::Result<String> {
        if path != "sample" {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let pinned = self.sample.metadata()?;
        let named = fs::symlink_metadata(self.project.path().join("sample"))?;
        if !named.is_file()
            || pinned.nlink() != 1
            || pinned.dev() != named.dev()
            || pinned.ino() != named.ino()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.reads += 1;
        let mut bytes = [0; 64];
        let n = self.sample.read_at(&mut bytes, 0)?;
        String::from_utf8(bytes[..n].to_vec()).map_err(|_| io::ErrorKind::InvalidData.into())
    }
}

#[test]
fn only_the_unaliased_seeded_file_can_be_read() {
    let mut scope = Scope::new().unwrap();
    for path in [
        "",
        "./sample",
        "../sample",
        "/sample",
        "sample/",
        "sample\0",
    ] {
        assert!(scope.read(path).is_err());
    }
    let sample = scope.project.path().join("sample");
    let alias = scope.project.path().join("alias");
    fs::hard_link(&sample, &alias).unwrap();
    assert!(scope.read("sample").is_err());
    fs::remove_file(&sample).unwrap();
    std::os::unix::fs::symlink(&alias, &sample).unwrap();
    assert!(scope.read("sample").is_err());
    fs::remove_file(&sample).unwrap();
    fs::write(&sample, "replacement").unwrap();
    assert!(scope.read("sample").is_err());
    assert_eq!(scope.reads(), 0);
    fs::remove_file(&sample).unwrap();
    fs::rename(&alias, &sample).unwrap();
    assert_eq!(scope.read("sample").unwrap(), "original");
    assert_eq!(scope.reads(), 1);
}
