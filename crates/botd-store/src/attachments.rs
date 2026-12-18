//! Attachment files, stored by content hash in a folder under the data directory.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use botd_domain::ContentHash;
use sha2::{Digest, Sha256};
use uuid::Uuid;

const TEMP_PREFIX: &str = ".tmp-";

/// What [`Attachments::import_from`] copied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Copied {
    /// Files now in this folder that the source holds, copied or already there.
    pub files: u64,
    pub bytes: u64,
    /// Names in the source that are not a hash, which are not attachments
    /// and were left alone.
    pub skipped: Vec<String>,
}

/// The attachment folder. A file is named by the 64 lowercase hex digits of
/// its bytes' SHA-256, which is its [`ContentHash`] without the `sha256:`
/// prefix. Files are immutable once written.
pub struct Attachments {
    dir: PathBuf,
}

impl Attachments {
    /// Opens or creates the folder, owner-only, and removes temporary files a
    /// crash left behind. An existing folder that group or others can reach
    /// is made owner-only.
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        create_owner_only_dir(&dir)?;
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(TEMP_PREFIX) {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(Self { dir })
    }

    /// Stores the bytes `reader` yields and returns their hash. Readers see
    /// the whole file or none of it: the bytes go to a temporary file that is
    /// flushed and then renamed into place.
    pub fn put(&self, mut reader: impl Read) -> io::Result<ContentHash> {
        let temp = self.dir.join(format!("{TEMP_PREFIX}{}", Uuid::new_v4()));
        let result = (|| {
            let mut file = create_owner_only_file(&temp)?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0; 64 * 1024];
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                hasher.update(&buf[..n]);
                file.write_all(&buf[..n])?;
            }
            file.sync_all()?;
            let hash = ContentHash::from_sha256(hasher.finalize().into());
            fs::rename(&temp, self.path(&hash))?;
            botd_os::private::sync_dir(&self.dir)?;
            Ok(hash)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    /// Copies every attachment of the folder `from` into this one, and says
    /// how many files and bytes are there now. `from` may be the folder of a
    /// running server: nothing in it is changed, and it is not opened with
    /// [`open`](Self::open), which removes the temporary files of a `put` in
    /// progress. A file `from` loses while this runs, because the activity
    /// log was pruned, is skipped. A folder that does not exist holds
    /// nothing.
    ///
    /// A file whose name is not a hash is no attachment: it is left out and
    /// named in [`Copied::skipped`]. A file this folder has already is not
    /// written again: files are immutable, and a reader checks one against
    /// its name. Any other is stored by what its bytes hash to, and one whose
    /// name is not that hash is corrupt, so the copy fails with
    /// [`io::ErrorKind::InvalidData`] naming it, and a backup never keeps
    /// bytes that its restore would refuse.
    pub fn import_from(&self, from: &Path) -> io::Result<Copied> {
        let entries = match fs::read_dir(from) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Copied::default()),
            Err(e) => return Err(e),
        };
        let mut copied = Copied::default();
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(TEMP_PREFIX) {
                continue;
            }
            if !is_hash_name(&name) {
                copied.skipped.push(name);
                continue;
            }
            let file = match File::open(entry.path()) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let bytes = file.metadata()?.len();
            let present = self
                .dir
                .join(&name)
                .metadata()
                .is_ok_and(|m| m.len() == bytes);
            if !present && self.put(file)?.hex() != name {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "attachment {} does not match its name",
                        entry.path().display()
                    ),
                ));
            }
            copied.files += 1;
            copied.bytes += bytes;
        }
        Ok(copied)
    }

    /// Opens a stored file for reading, at its start, once its bytes are
    /// known to match `hash`.
    ///
    /// The whole file is read and hashed first, so a caller streaming it to a
    /// harness never sends bytes that turn out to be wrong. A file that does
    /// not match fails with [`io::ErrorKind::InvalidData`]. Files are
    /// content-addressed and never rewritten, so the check holds for the
    /// read that follows. A [`ContentHash`] is always a SHA-256 digest, so a
    /// hash from a client can never name another path.
    pub fn open_file(&self, hash: &ContentHash) -> io::Result<File> {
        let mut file = File::open(self.path(hash))?;
        let mut hasher = Sha256::new();
        io::copy(&mut file, &mut hasher)?;
        if ContentHash::from_sha256(hasher.finalize().into()) != *hash {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("attachment {hash} does not match its hash"),
            ));
        }
        file.seek(SeekFrom::Start(0))?;
        Ok(file)
    }

    /// Removes the file, and says whether there was one. The caller makes
    /// sure nothing refers to it: a file is shared by every body and every
    /// attachment whose bytes are the same.
    pub fn remove(&self, hash: &ContentHash) -> io::Result<bool> {
        match fs::remove_file(self.path(hash)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn path(&self, hash: &ContentHash) -> PathBuf {
        self.dir.join(hash.hex())
    }
}

/// Whether `name` is the 64 lowercase hex digits of a SHA-256 digest.
fn is_hash_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(unix)]
fn create_owner_only_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut permissions = fs::metadata(dir)?.permissions();
    if permissions.mode() & 0o077 != 0 {
        permissions.set_mode(permissions.mode() & 0o700);
        fs::set_permissions(dir, permissions)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_owner_only_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn create_owner_only_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn create_owner_only_file(path: &Path) -> io::Result<File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}
