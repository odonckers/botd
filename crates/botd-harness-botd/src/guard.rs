//! What the file tools keep out of the model's reach. A page the model
//! fetches can tell it to read a key, so the files that hold credentials
//! and the memory of botd's own process are refused, however the model
//! names them: by a relative path, through a symlink, through `/proc/self`,
//! or by a hard link.
//!
//! A path may still leave the thread's folder, as the file tools allow. Only
//! these are closed. `bash` is not covered: it runs the user's own commands
//! with the user's own permissions, and in `approval_required` the user
//! reads each one first.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::files::real_path;

#[derive(Clone, Default)]
pub struct Guard(Arc<Closed>);

#[derive(Default)]
struct Closed {
    /// Paths, as written and with their symlinks resolved, and everything
    /// under them.
    paths: Vec<PathBuf>,
    /// The files themselves, whatever path reaches them.
    files: BTreeSet<(u64, u64)>,
}

impl Guard {
    /// Closes `protected`, the credential files of every configured
    /// profile, and the memory of this process.
    pub fn new(protected: &[PathBuf]) -> Self {
        let mut closed = Closed::default();
        for path in protected {
            closed.paths.push(path.clone());
            closed.paths.push(real_path(path));
            if let Ok(meta) = std::fs::metadata(path)
                && let Some(key) = file_key(&meta, path)
            {
                closed.files.insert(key);
            }
        }
        for own in [
            "/proc/self".to_owned(),
            "/proc/thread-self".to_owned(),
            format!("/proc/{}", std::process::id()),
        ] {
            closed.paths.push(real_path(Path::new(&own)));
            closed.paths.push(PathBuf::from(own));
        }
        Self(Arc::new(closed))
    }

    fn under_closed_path(&self, path: &Path) -> bool {
        self.0.paths.iter().any(|closed| path.starts_with(closed))
    }

    fn is_closed_file(&self, meta: &std::fs::Metadata, path: &Path) -> bool {
        file_key(meta, path).is_some_and(|key| self.0.files.contains(&key))
    }

    /// Refuses `path`, an absolute path, when it is closed.
    pub fn check(&self, path: &Path) -> Result<(), String> {
        let real = real_path(path);
        let closed = self.under_closed_path(path)
            || self.under_closed_path(&real)
            || std::fs::metadata(&real).is_ok_and(|m| self.is_closed_file(&m, &real));
        if closed {
            return Err(format!(
                "{}: botd keeps this out of reach: it holds credentials, or it is the memory of botd's own process",
                path.display()
            ));
        }
        Ok(())
    }

    /// Whether a walk may go on to `path`, an entry under a folder `check`
    /// let through.
    pub fn allows_entry(&self, path: &Path, meta: Option<&std::fs::Metadata>) -> bool {
        !self.under_closed_path(path) && !meta.is_some_and(|m| self.is_closed_file(m, path))
    }
}

/// What names the file `meta` describes, at `path`, whatever path reaches
/// it, a hard link included: its device and inode on Unix. On Windows, its
/// index on its volume, which a hard link shares; a file on another volume
/// with the same index is refused too, which errs on the closed side.
#[cfg_attr(
    unix,
    expect(
        clippy::unnecessary_wraps,
        reason = "Windows cannot always read the index"
    )
)]
fn file_key(meta: &std::fs::Metadata, path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let _ = path;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        let _ = meta;
        botd_os::private::file_id(path).ok().map(|id| (0, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard_for(file: &Path) -> Guard {
        Guard::new(&[file.to_owned()])
    }

    // Unix only: making a symlink on Windows needs a privilege.
    #[cfg(unix)]
    #[test]
    fn a_credential_file_is_closed_by_path_symlink_and_hard_link() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        std::fs::write(&key, "sk-secret").unwrap();
        std::os::unix::fs::symlink(&key, dir.path().join("soft")).unwrap();
        std::fs::hard_link(&key, dir.path().join("hard")).unwrap();
        let guard = guard_for(&key);
        for name in ["key", "soft", "hard", "sub/../key"] {
            assert!(guard.check(&dir.path().join(name)).is_err(), "{name}");
        }
        std::fs::write(dir.path().join("other"), "x").unwrap();
        assert!(guard.check(&dir.path().join("other")).is_ok());
        assert!(guard.check(&dir.path().join("new-file")).is_ok());
    }

    #[test]
    fn a_credential_file_that_does_not_exist_yet_cannot_be_created() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("later");
        assert!(guard_for(&key).check(&key).is_err());
    }

    #[test]
    fn the_memory_of_this_process_is_closed_by_every_name() {
        let guard = Guard::new(&[]);
        let pid = std::process::id();
        for path in [
            "/proc/self/environ".to_owned(),
            "/proc/self/mem".to_owned(),
            format!("/proc/{pid}/environ"),
            format!("/proc/{pid}/cmdline"),
            "/proc/thread-self/environ".to_owned(),
            "/proc/nothing/../self/environ".to_owned(),
            "/proc/self/root/proc/self/environ".to_owned(),
        ] {
            assert!(guard.check(Path::new(&path)).is_err(), "{path}");
        }
        assert!(guard.check(Path::new("/proc/self")).is_err());
        assert!(guard.check(Path::new("/proc/meminfo")).is_ok());
    }

    #[test]
    fn a_walk_skips_a_closed_file_it_meets() {
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("key");
        std::fs::write(&key, "sk-secret").unwrap();
        std::fs::hard_link(&key, dir.path().join("hard")).unwrap();
        let guard = guard_for(&key);
        let meta = std::fs::metadata(dir.path().join("hard")).unwrap();
        assert!(!guard.allows_entry(&dir.path().join("hard"), Some(&meta)));
        assert!(!guard.allows_entry(&key, None));
        assert!(guard.allows_entry(&dir.path().join("fine"), None));
    }
}
