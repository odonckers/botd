//! Looking at files for a change, for the two things the server reloads
//! while it runs: `config.toml` and the bot files.
//!
//! What is compared is what the files hold, not their modification time and
//! size: an editor or a script that rewrites a file in place within the
//! clock's granularity, keeping its length, changes neither. A [`Stamp`] is
//! taken before the thing it stands for is loaded, so a change made while
//! the server starts, which can take seconds, is still seen.

use std::collections::hash_map::DefaultHasher;
use std::future::Future;
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What some files held when they were looked at: a hash of their names and
/// bytes, or `None` where they were missing or could not be read. The hash
/// only has to tell two contents of one run apart, so it is not a
/// cryptographic one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Stamp(Option<u64>);

impl Stamp {
    /// A file's bytes.
    pub fn of_file(path: &Path) -> Self {
        Self(std::fs::read(path).ok().map(|bytes| hash(&bytes)))
    }

    /// The names and bytes of the files directly in `dir` with `extension`.
    /// A directory that cannot be listed is a stamp of its own, so that it
    /// is seen to come back.
    pub fn of_dir(dir: &Path, extension: &str) -> Self {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Self(None);
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|x| x == extension))
            .collect();
        files.sort();
        let mut hasher = DefaultHasher::new();
        for file in &files {
            file.file_name().hash(&mut hasher);
            std::fs::read(file).ok().hash(&mut hasher);
        }
        Self(Some(hasher.finish()))
    }
}

fn hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Calls `changed` each time `look` finds something other than `seen`, which
/// is what it found before what the caller loaded was loaded, for as long
/// as the task runs.
pub async fn follow<Fut: Future<Output = ()>>(
    every: Duration,
    mut seen: Stamp,
    look: impl Fn() -> Stamp,
    mut changed: impl FnMut() -> Fut,
) {
    loop {
        tokio::time::sleep(every).await;
        let now = look();
        if now != seen {
            seen = now;
            changed().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    async fn count_after(count: &AtomicUsize, at_least: usize) -> usize {
        for _ in 0..500 {
            if count.load(Ordering::SeqCst) >= at_least {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        count.load(Ordering::SeqCst)
    }

    fn watch(dir: &Path, seen: Stamp, count: &Arc<AtomicUsize>) -> tokio::task::JoinHandle<()> {
        let (look, count) = (dir.to_owned(), Arc::clone(count));
        tokio::spawn(follow(
            Duration::from_millis(10),
            seen,
            move || Stamp::of_dir(&look, "toml"),
            move || {
                let count = Arc::clone(&count);
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                }
            },
        ))
    }

    #[tokio::test]
    async fn a_file_added_changed_or_removed_is_seen_and_nothing_else_is() {
        let dir = tempfile::tempdir().unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let task = watch(dir.path(), Stamp::of_dir(dir.path(), "toml"), &count);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(count.load(Ordering::SeqCst), 0);

        let file = dir.path().join("scout.toml");
        std::fs::write(&file, "a = 1\n").unwrap();
        assert_eq!(count_after(&count, 1).await, 1);
        // A file of another kind is not one of those looked at.
        std::fs::write(dir.path().join("scout.soul.md"), "soul\n").unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(count.load(Ordering::SeqCst), 1);
        std::fs::write(&file, "a = 2\n").unwrap();
        assert_eq!(count_after(&count, 2).await, 2);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(count_after(&count, 3).await, 3);
        task.abort();
    }

    /// The caller takes its stamp, then loads, then spends a while starting.
    /// A change made in that while is not what it loaded.
    #[tokio::test]
    async fn a_change_made_after_the_stamp_was_taken_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "a = 1\n").unwrap();
        let loaded = Stamp::of_file(&file);
        std::fs::write(&file, "a = 2\n").unwrap();
        let count = Arc::new(AtomicUsize::new(0));
        let look = file.clone();
        let task = tokio::spawn(follow(
            Duration::from_millis(10),
            loaded,
            move || Stamp::of_file(&look),
            {
                let count = Arc::clone(&count);
                move || {
                    let count = Arc::clone(&count);
                    async move {
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                }
            },
        ));
        assert_eq!(count_after(&count, 1).await, 1);
        task.abort();
    }

    /// A rewrite that keeps the file's length, and its modification time as
    /// a tool that restores it does, still changes what the file says.
    #[test]
    fn a_rewrite_with_the_same_size_and_time_is_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "limit = \"1KiB\"\n").unwrap();
        let before = std::fs::metadata(&file).unwrap();
        let (modified, len) = (before.modified().unwrap(), before.len());
        let loaded = Stamp::of_file(&file);
        std::fs::write(&file, "limit = \"2KiB\"\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let after = std::fs::metadata(&file).unwrap();
        assert_eq!((after.modified().unwrap(), after.len()), (modified, len));
        assert_ne!(Stamp::of_file(&file), loaded);
    }

    #[test]
    fn a_directory_that_cannot_be_listed_is_not_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        assert_ne!(
            Stamp::of_dir(&dir.path().join("none"), "toml"),
            Stamp::of_dir(dir.path(), "toml")
        );
    }
}
