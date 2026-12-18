//! Folders and files only their owner can read.
//!
//! On Unix a folder gets mode `0700` and a file `0600`. On Windows a new
//! folder or file takes the access list of the folder it is made in. botd's
//! folders are under the user's profile, whose list grants the user, the
//! system and administrators, and no other user, so nothing more is set.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;

/// Creates `dir` and its parents, owner-only, or narrows an existing one.
pub fn create_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

/// Creates `dir` and its parents, owner-only, and leaves an existing one
/// as it is.
pub fn create_dir_keeping(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(dir)
    }
}

/// Options that create a file only its owner can read and write.
pub fn file() -> OpenOptions {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
}

/// Narrows an existing file to its owner.
pub fn restrict(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Why a file is not owner-only, or `None` when it is: owned by this user
/// and not readable or writable by anyone else. Always `None` on Windows,
/// where the file has its folder's access list.
pub fn not_owner_only(meta: &fs::Metadata) -> Option<&'static str> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if meta.uid() != rustix::process::geteuid().as_raw() {
            return Some("owned by another user");
        }
        (meta.mode() & 0o077 != 0).then_some("readable or writable by others")
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// Whether `path` is a file this user may run: an executable mode bit on
/// Unix, a program extension on Windows.
pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["exe", "com", "cmd", "bat"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        })
    }
}

/// A number that names the file at `path` on its volume, and changes when
/// the file is replaced by another under the same name: the inode on Unix,
/// the file index on Windows.
pub fn file_id(path: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Ok(fs::metadata(path)?.ino())
    }
    #[cfg(windows)]
    {
        crate::win::file_index(&fs::File::open(path)?)
    }
}

/// Makes the entries of `dir`, such as a file just renamed into it, durable.
/// Windows cannot open a folder as a file and makes a rename durable itself,
/// so there it does nothing.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}
