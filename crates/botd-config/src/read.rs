//! Reading a configuration file without trusting what sits at its path.
//!
//! A project's `.botd.toml` arrives with a clone, so whatever is at that path
//! may be a link to a device, a FIFO that blocks forever, or gigabytes of text.
//! Every file this crate reads goes through [`read_text`].

use std::fs;
use std::io::{self, Read};
use std::path::Path;

/// The largest file botd reads as configuration: 1 MiB.
pub const MAX_FILE_BYTES: u64 = 1 << 20;

/// Whether a symbolic link at the path is followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Links {
    /// The user's own files, which may be links into a dotfiles repository.
    Follow,
    /// A project file, which a repository supplies.
    Refuse,
}

/// Reads a regular file of at most [`MAX_FILE_BYTES`] as UTF-8 text.
/// `Ok(None)` when nothing is at the path.
///
/// Never blocks on a FIFO and never reads more than the cap plus one byte.
pub(crate) fn read_text(path: &Path, links: Links) -> io::Result<Option<String>> {
    let found = match links {
        Links::Follow => fs::metadata(path),
        Links::Refuse => fs::symlink_metadata(path),
    };
    match found {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        found => check_type(&found?)?,
    }
    let file = match open(path, links) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    // The path may have changed between the check and the open.
    check_type(&file.metadata()?)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(refused("is larger than 1 MiB"));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| refused("is not UTF-8 text"))
}

fn check_type(meta: &fs::Metadata) -> io::Result<()> {
    let kind = meta.file_type();
    if kind.is_symlink() {
        Err(refused(
            "is a symbolic link; botd does not follow links in a project",
        ))
    } else if kind.is_dir() {
        Err(refused("is a directory"))
    } else if !kind.is_file() {
        Err(refused("is not a regular file"))
    } else {
        Ok(())
    }
}

/// Opens without blocking, so a FIFO swapped in after the check cannot hang
/// the read, and without following a final link when links are refused.
#[cfg(unix)]
fn open(path: &Path, links: Links) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut flags = libc::O_NONBLOCK;
    if links == Links::Refuse {
        flags |= libc::O_NOFOLLOW;
    }
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
}

#[cfg(not(unix))]
fn open(path: &Path, _links: Links) -> io::Result<fs::File> {
    fs::File::open(path)
}

fn refused(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
