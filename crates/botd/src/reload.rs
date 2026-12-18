//! Applying the live keys of the server's configuration while it runs.
//!
//! The server watches `config.toml` by its content. It takes a hash of the
//! file before it loads the configuration it starts with, so a change made
//! while the server starts, which can take seconds, is still seen. When the
//! content changes the watch loads every layer again and hands the result to
//! the server, which applies the keys it can change while it runs
//! ([`botd_server::LiveKeys`]). A file that does not load changes nothing,
//! and the error is printed.
//!
//! The content is what is compared, not the file's modification time and
//! size: an editor or a script that rewrites a file in place within the
//! clock's granularity, keeping its length, changes neither.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::io::Write as _;
use std::path::Path;
use std::time::Duration;

use botd_config::{Config, Location, XdgPaths};

/// How often the file is looked at.
pub const EVERY: Duration = Duration::from_secs(2);

/// What the file held when it was looked at: a hash of its bytes, or `None`
/// if it was missing or could not be read. The hash only has to tell two
/// contents of one run apart, so it is not a cryptographic one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seen(Option<u64>);

impl Seen {
    pub fn of(path: &Path) -> Self {
        Self(std::fs::read(path).ok().map(|bytes| {
            let mut hasher = DefaultHasher::new();
            bytes.hash(&mut hasher);
            hasher.finish()
        }))
    }
}

/// Calls `apply` with the configuration each time the file changes from
/// `seen`, which is how it was when the configuration the server runs with
/// was loaded, for as long as the task runs. `flags` are the command line's
/// settings, which stay in force over the file.
pub async fn follow(
    paths: XdgPaths,
    flags: Vec<String>,
    every: Duration,
    mut seen: Seen,
    mut apply: impl FnMut(&Config) + Send,
) {
    let file = paths.path(Location::ConfigFile);
    loop {
        tokio::time::sleep(every).await;
        let now = Seen::of(&file);
        if now == seen {
            continue;
        }
        seen = now;
        match crate::config::load(&paths, &flags) {
            Ok(effective) => apply(&effective.config),
            // Stderr may be gone; the server goes on without it.
            Err(e) => {
                let _ = writeln!(
                    std::io::stderr(),
                    "botd: {e}\nbotd: keeping the last valid configuration"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    fn paths(root: &Path) -> XdgPaths {
        let root = root.to_owned();
        XdgPaths::resolve(&root.clone(), |name| {
            name.strip_prefix("XDG_")
                .map(|n| root.join(n.to_lowercase()).into_os_string())
        })
        .unwrap()
    }

    /// What was applied once `count` configurations were.
    async fn limits_after(seen: &Arc<Mutex<Vec<u64>>>, count: usize) -> Vec<u64> {
        for _ in 0..500 {
            if seen.lock().unwrap().len() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        seen.lock().unwrap().clone()
    }

    #[tokio::test]
    async fn a_changed_file_is_applied_and_a_bad_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let file = paths.path(Location::ConfigFile);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[store]\ninline_limit = \"1KiB\"\n").unwrap();

        let seen = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(follow(
            paths.clone(),
            Vec::new(),
            Duration::from_millis(10),
            Seen::of(&file),
            {
                let seen = Arc::clone(&seen);
                move |config: &Config| seen.lock().unwrap().push(config.store.inline_limit.bytes())
            },
        ));
        // Nothing changed yet, so nothing is applied.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(seen.lock().unwrap().is_empty());

        std::fs::write(&file, "[store]\ninline_limit = \"2KiB\"\n").unwrap();
        assert_eq!(limits_after(&seen, 1).await, [2048]);

        // A file that does not load applies nothing and does not stop the
        // watch.
        std::fs::write(&file, "[store]\ninline_limit = \"a lot\"\n").unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(seen.lock().unwrap().clone(), [2048]);
        std::fs::write(&file, "[store]\ninline_limit = \"4KiB\"\n").unwrap();
        assert_eq!(limits_after(&seen, 2).await, [2048, 4096]);
        task.abort();
    }

    /// The limits `follow` applies when it starts from `seen`, the file as
    /// the server's load left it.
    async fn applied_after(paths: &XdgPaths, seen: Seen) -> Vec<u64> {
        let applied = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(follow(
            paths.clone(),
            Vec::new(),
            Duration::from_millis(10),
            seen,
            {
                let applied = Arc::clone(&applied);
                move |config: &Config| {
                    applied
                        .lock()
                        .unwrap()
                        .push(config.store.inline_limit.bytes());
                }
            },
        ));
        let limits = limits_after(&applied, 1).await;
        task.abort();
        limits
    }

    /// The server loads the file, then spends a while starting. A change made
    /// in that while is not the file the server loaded, and is applied.
    #[tokio::test]
    async fn a_change_made_while_the_server_started_is_applied() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let file = paths.path(Location::ConfigFile);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[store]\ninline_limit = \"1KiB\"\n").unwrap();
        let loaded = Seen::of(&file);
        std::fs::write(&file, "[store]\ninline_limit = \"2KiB\"\n").unwrap();
        assert_eq!(applied_after(&paths, loaded).await, [2048]);
    }

    /// A rewrite that keeps the file's length, and its modification time as
    /// a tool that restores it does, still changes what the file says.
    #[tokio::test]
    async fn a_rewrite_with_the_same_size_and_time_is_applied() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let file = paths.path(Location::ConfigFile);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[store]\ninline_limit = \"1KiB\"\n").unwrap();
        let before = std::fs::metadata(&file).unwrap();
        let (modified, len) = (before.modified().unwrap(), before.len());
        let loaded = Seen::of(&file);
        std::fs::write(&file, "[store]\ninline_limit = \"2KiB\"\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let after = std::fs::metadata(&file).unwrap();
        assert_eq!((after.modified().unwrap(), after.len()), (modified, len));
        assert_eq!(applied_after(&paths, loaded).await, [2048]);
    }
}
