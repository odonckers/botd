//! Applying the live keys of the server's configuration while it runs.
//!
//! The server watches `config.toml` by its content, as it does the bot
//! files ([`botd_server::watch`]). When the content changes the watch loads
//! every layer again and hands the result to the server, which applies the
//! keys it can change while it runs ([`botd_server::LiveKeys`]). A file that
//! does not load changes nothing, and the error is printed.

use std::future::Future;
use std::io::Write as _;
use std::time::Duration;

use botd_config::{Config, Location, XdgPaths};
use botd_server::watch::{self, Stamp};

/// How often the file is looked at.
pub const EVERY: Duration = Duration::from_secs(2);

/// Calls `apply` with the configuration each time the file changes from
/// `seen`, which is how it was when the configuration the server runs with
/// was loaded, for as long as the task runs. `flags` are the command line's
/// settings, which stay in force over the file.
pub async fn follow<Fut: Future<Output = ()>>(
    paths: XdgPaths,
    flags: Vec<String>,
    every: Duration,
    seen: Stamp,
    apply: impl Fn(Config) -> Fut,
) {
    let file = paths.path(Location::ConfigFile);
    let (paths, flags, apply) = (&paths, &flags, &apply);
    watch::follow(
        every,
        seen,
        || Stamp::of_file(&file),
        || async move {
            match crate::config::load(paths, flags) {
                Ok(effective) => apply(effective.config).await,
                // Stderr may be gone; the server goes on without it.
                Err(e) => {
                    let _ = writeln!(
                        std::io::stderr(),
                        "botd: {e}\nbotd: keeping the last valid configuration"
                    );
                }
            }
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use std::path::Path;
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
            Stamp::of_file(&file),
            {
                let seen = Arc::clone(&seen);
                move |config: Config| {
                    let seen = Arc::clone(&seen);
                    async move { seen.lock().unwrap().push(config.store.inline_limit.bytes()) }
                }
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
