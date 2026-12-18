//! Commands and the web: `bash` and `search` run as child processes owned
//! by the server's process ledger, and `fetch` is one HTTP request.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_harness::domain::ThreadId;
use botd_harness::{BoxFuture, ProcessLedger, ProgramSpec, Stderr};
use tokio::io::AsyncReadExt as _;
use tokio_util::sync::CancellationToken;

use crate::files::tail;

/// How much of a command's output is kept to answer with. The model gets
/// the last [`crate::files::MAX_BYTES`] of it.
const KEPT: usize = 1024 * 1024;
/// How long the pipe may stay open after the command itself has exited, as
/// when it left a helper holding it.
const AFTER_EXIT: Duration = Duration::from_millis(300);

/// What the model's command did.
#[derive(Debug, PartialEq, Eq)]
pub struct Ran {
    pub output: String,
    /// `None` when the command was killed.
    pub exit_code: Option<i32>,
    pub timed_out: Option<Duration>,
    pub interrupted: bool,
}

/// Where and how a command runs: in the thread's folder, with the
/// profile's environment, in a process group the ledger owns.
#[derive(Clone)]
pub struct Runner {
    pub ledger: Arc<ProcessLedger>,
    pub env: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
    pub thread: ThreadId,
}

pub type OnOutput<'a> = &'a mut (dyn FnMut(String) -> BoxFuture<'static, ()> + Send);

/// The shell the `bash` tool runs: bash where there is one, else `sh`.
#[cfg(not(windows))]
fn shell() -> Option<PathBuf> {
    ["/bin/bash", "/usr/bin/bash", "/bin/sh"]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .or_else(|| Some(PathBuf::from("/bin/sh")))
}

/// The shell the `bash` tool runs: Git for Windows' bash, where it was
/// installed or on the path. Never the `bash.exe` under the Windows folder,
/// which starts WSL instead.
#[cfg(windows)]
fn shell() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let windows = var("SystemRoot");
    let installed = ["ProgramFiles", "ProgramW6432"]
        .into_iter()
        .filter_map(var)
        .chain(var("LOCALAPPDATA").map(|d| d.join("Programs")))
        .map(|d| d.join("Git").join("bin").join("bash.exe"));
    let on_path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|d| !windows.as_ref().is_some_and(|w| d.starts_with(w)))
        .map(|d| d.join("bash.exe"));
    installed
        .chain(on_path)
        .find(|p| p.is_absolute() && p.is_file())
}

impl Runner {
    /// Runs `command` in the shell. Standard error joins standard output.
    pub async fn shell(
        &self,
        command: &str,
        timeout: Option<Duration>,
        cancel: &CancellationToken,
        on_output: OnOutput<'_>,
    ) -> Result<Ran, String> {
        let args = vec![
            "-c".into(),
            "exec 2>&1; eval \"$1\"".into(),
            "botd".into(),
            command.into(),
        ];
        let Some(shell) = shell() else {
            return Err("no bash to run the command in: install Git for Windows".to_owned());
        };
        self.run(shell, args, timeout, cancel, on_output).await
    }

    pub async fn run(
        &self,
        program: PathBuf,
        args: Vec<OsString>,
        timeout: Option<Duration>,
        cancel: &CancellationToken,
        on_output: OnOutput<'_>,
    ) -> Result<Ran, String> {
        let mut process = self
            .ledger
            .spawn(ProgramSpec {
                program: program.clone(),
                args,
                cwd: self.cwd.clone(),
                env: self.env.clone(),
                stderr: Stderr::Discarded,
                thread: Some(self.thread),
            })
            .await
            .map_err(|e| format!("{} did not start: {e}", program.display()))?;
        // The command reads an empty input, not the gate's pipe.
        drop(process.child_mut().stdin.take());
        let Some(mut stdout) = process.child_mut().stdout.take() else {
            return Err("the command has no output pipe".to_owned());
        };
        let mut kept: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; 8192];
        let mut status = None;
        let mut interrupted = false;
        let mut timed_out = None;
        let deadline = timeout.map(|t| tokio::time::Instant::now() + t);
        let sleep_until = async {
            match deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(sleep_until);
        let mut eof = false;
        // Ends when the command has exited and its pipe is drained, or at
        // once on an interrupt or the deadline, whether or not the pipe is
        // still open: a command can close its output and keep running.
        while !(eof && status.is_some()) {
            let after_exit = async {
                if status.is_some() {
                    tokio::time::sleep(AFTER_EXIT).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => { interrupted = true; break; }
                () = &mut sleep_until => { timed_out = timeout; break; }
                () = after_exit => break,
                read = stdout.read(&mut buf), if !eof => match read {
                    Ok(0) | Err(_) => eof = true,
                    Ok(n) => {
                        kept.extend_from_slice(&buf[..n]);
                        if kept.len() > KEPT {
                            kept.drain(..kept.len() - KEPT);
                        }
                        on_output(String::from_utf8_lossy(&buf[..n]).into_owned()).await;
                    }
                },
                waited = process.child_mut().wait(), if status.is_none() => {
                    status = Some(waited.ok().and_then(|s| s.code()));
                }
            }
        }
        // Whatever the command left running ends with it.
        process.terminate(Duration::ZERO).await;
        Ok(Ran {
            output: String::from_utf8_lossy(&kept).into_owned(),
            exit_code: status.flatten(),
            timed_out,
            interrupted,
        })
    }
}

/// What the model is told a command did.
pub fn describe(ran: &Ran) -> (String, bool) {
    let (mut text, cut) = tail(&ran.output);
    if cut {
        text.insert_str(0, "[Output truncated to its last lines]\n");
    }
    let mut is_error = false;
    if let Some(after) = ran.timed_out {
        let _ = write!(
            text,
            "

Command timed out after {} seconds",
            after.as_secs()
        );
        is_error = true;
    } else if ran.interrupted {
        text.push_str("\n\nCommand interrupted");
        is_error = true;
    } else if let Some(code) = ran.exit_code.filter(|c| *c != 0) {
        let _ = write!(text, "\n\nCommand exited with code {code}");
        is_error = true;
    }
    if text.is_empty() {
        text.push_str("(no output)");
    }
    (text, is_error)
}

/// The text of an HTML page: tags dropped, scripts and styles removed.
pub fn html_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let Some(close) = rest[open..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[open + 1..open + close].to_ascii_lowercase();
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        rest = &rest[open + close + 1..];
        if matches!(name.as_str(), "script" | "style") && !tag.starts_with('/') {
            // Everything up to the closing tag is code, whatever it holds.
            let end = format!("</{name}");
            rest = match rest.to_ascii_lowercase().find(&end) {
                Some(at) => rest[at..].find('>').map_or("", |g| &rest[at + g + 1..]),
                None => "",
            };
        } else if matches!(
            name.as_str(),
            "p" | "br" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
        ) {
            out.push('\n');
        }
    }
    out.push_str(rest);
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let mut lines: Vec<&str> = Vec::new();
    for line in decoded.lines().map(str::trim) {
        if !(line.is_empty() && lines.last().is_none_or(|l| l.is_empty())) {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_reduced_to_its_text() {
        let text = html_text(
            "<html><head><style>p{}</style><script>var x = 1 < 2;</script></head><body><h1>Title</h1><p>One &amp; two</p></body></html>",
        );
        assert_eq!(text, "Title\n\nOne & two");
    }

    use botd_harness::ServerInstanceId;

    /// The environment a command needs to start: a short path on Unix, and
    /// the path and system folder Git's bash looks for on Windows.
    fn shell_env() -> Vec<(OsString, OsString)> {
        if cfg!(windows) {
            ["PATH", "SystemRoot"]
                .into_iter()
                .filter_map(|k| Some((k.into(), std::env::var_os(k)?)))
                .collect()
        } else {
            vec![("PATH".into(), "/usr/bin:/bin".into())]
        }
    }

    fn runner(dir: &std::path::Path) -> Runner {
        Runner {
            ledger: ProcessLedger::open(&dir.join("ledger"), ServerInstanceId::random()).unwrap(),
            env: shell_env(),
            cwd: dir.to_owned(),
            thread: ThreadId::from_u128(1),
        }
    }

    /// A command that closes its output and keeps running, as a daemon does.
    const SILENT_SLEEP: &str = "exec >/dev/null 2>&1; sleep 30";

    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_that_closes_its_output_still_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut ignore = |_: String| Box::pin(async {}) as BoxFuture<'static, ()>;
        let started = std::time::Instant::now();
        let ran = tokio::time::timeout(
            Duration::from_secs(10),
            runner(dir.path()).shell(
                SILENT_SLEEP,
                Some(Duration::from_secs(1)),
                &CancellationToken::new(),
                &mut ignore,
            ),
        )
        .await
        .expect("the timeout ended the command")
        .unwrap();
        assert_eq!(ran.timed_out, Some(Duration::from_secs(1)));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_that_closes_its_output_still_stops_on_an_interrupt() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            later.cancel();
        });
        let mut ignore = |_: String| Box::pin(async {}) as BoxFuture<'static, ()>;
        let ran = tokio::time::timeout(
            Duration::from_secs(10),
            runner(dir.path()).shell(SILENT_SLEEP, None, &cancel, &mut ignore),
        )
        .await
        .expect("the interrupt ended the command")
        .unwrap();
        assert!(ran.interrupted);
        assert_eq!(ran.exit_code, None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_that_closes_its_output_and_exits_ends_with_its_status() {
        let dir = tempfile::tempdir().unwrap();
        let mut ignore = |_: String| Box::pin(async {}) as BoxFuture<'static, ()>;
        let ran = runner(dir.path())
            .shell(
                "echo hi; exec >/dev/null 2>&1; sleep 0.3; exit 4",
                None,
                &CancellationToken::new(),
                &mut ignore,
            )
            .await
            .unwrap();
        assert_eq!(ran.exit_code, Some(4));
        assert_eq!(ran.output, "hi\n");
    }
}
