//! Applying the live keys of the server's configuration while it runs.
//!
//! The server watches `config.toml` by its modification time and size. When
//! the file changes it loads every layer again and hands the result to the
//! server, which applies the keys it can change while it runs
//! ([`botd_server::LiveKeys`]). A file that does not load changes nothing,
//! and the error is printed.

use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, SystemTime};

use botd_config::{Config, Location, XdgPaths};

/// How often the file is looked at.
pub const EVERY: Duration = Duration::from_secs(2);

/// A file as it was when last looked at, or `None` if it was missing.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Calls `apply` with the configuration each time the file changes, for as
/// long as the task runs. `flags` are the command line's settings, which
/// stay in force over the file.
pub async fn follow(
    paths: XdgPaths,
    flags: Vec<String>,
    every: Duration,
    mut apply: impl FnMut(&Config) + Send,
) {
    let file = paths.path(Location::ConfigFile);
    let mut seen = stamp(&file);
    loop {
        tokio::time::sleep(every).await;
        let now = stamp(&file);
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
}
