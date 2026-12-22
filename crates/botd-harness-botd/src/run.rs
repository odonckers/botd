//! Commands: `bash` and `search` run as child processes owned by the
//! server's process ledger.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_harness::domain::ThreadId;
use botd_harness::{BoxFuture, ProcessLedger, ProgramSpec, Stderr};
use tokio::io::AsyncReadExt as _;
use tokio_util::sync::CancellationToken;

use botd_loop_tools::command::Ran;

/// How much of a command's output is kept to answer with. The model gets
/// the last [`botd_loop_tools::files::MAX_BYTES`] of it.
const KEPT: usize = 1024 * 1024;
/// How long the pipe may stay open after the command itself has exited, as
/// when it left a helper holding it.
const AFTER_EXIT: Duration = Duration::from_millis(300);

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

fn shell() -> PathBuf {
    ["/bin/bash", "/usr/bin/bash", "/bin/sh"]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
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
        self.run(shell(), args, timeout, cancel, on_output).await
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
        let mut drain_until = None;
        let mut sending: Option<BoxFuture<'static, ()>> = None;
        while !(eof && status.is_some()) {
            let after_exit = async {
                if let Some(end) = drain_until {
                    tokio::time::sleep_until(end).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => { interrupted = true; break; }
                () = &mut sleep_until => { timed_out = timeout; break; }
                () = after_exit => break,
                waited = process.child_mut().wait(), if status.is_none() => {
                    status = Some(waited.ok().and_then(|s| s.code()));
                    drain_until = Some(tokio::time::Instant::now() + AFTER_EXIT);
                }
                () = async {
                    if let Some(send) = &mut sending {
                        send.await;
                    }
                }, if sending.is_some() => sending = None,
                read = stdout.read(&mut buf), if !eof && sending.is_none() => match read {
                    Ok(0) | Err(_) => eof = true,
                    Ok(n) => {
                        kept.extend_from_slice(&buf[..n]);
                        if kept.len() > KEPT {
                            kept.drain(..kept.len() - KEPT);
                        }
                        sending = Some(on_output(String::from_utf8_lossy(&buf[..n]).into_owned()));
                    }
                },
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

#[cfg(test)]
mod tests {
    use super::*;

    use botd_harness::ServerInstanceId;

    fn runner(dir: &std::path::Path) -> Runner {
        Runner {
            ledger: ProcessLedger::open(&dir.join("ledger"), ServerInstanceId::random()).unwrap(),
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cwd: dir.to_owned(),
            thread: ThreadId::from_u128(1),
        }
    }

    fn helper_running(pid: i32) -> bool {
        let output = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .expect("ps reads the helper's process state");
        if !output.status.success() {
            assert!(
                output.status.code() == Some(1)
                    && output.stdout.is_empty()
                    && output.stderr.is_empty(),
                "ps failed: {output:?}"
            );
            return false;
        }
        let state = std::str::from_utf8(&output.stdout).unwrap().trim();
        assert!(!state.is_empty(), "ps returned no process state");
        !state.starts_with('Z')
    }

    /// Interrupt a staged write only after both the file and a streamed
    /// readiness line exist. The helper belongs to this command's group.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn interrupt_during_streamed_write_stops_the_helper_and_keeps_prior_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let run = runner(dir.path());
        let cancel = CancellationToken::new();
        let command = r#"
            printf 'first' > staged.txt
            sleep 30 &
            helper=$!
            printf '%s\n' "$helper"
            wait "$helper"
            printf 'second' >> staged.txt
        "#;
        let mut streamed = String::new();
        let mut observe = |delta: String| {
            streamed.push_str(&delta);
            if streamed.ends_with('\n') {
                let pid = streamed.trim().parse::<i32>().unwrap();
                assert!(helper_running(pid));
                cancel.cancel();
            }
            Box::pin(async {}) as BoxFuture<'static, ()>
        };
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            run.shell(command, None, &cancel, &mut observe),
        )
        .await
        .expect("interrupt after first output")
        .unwrap();
        assert!(result.interrupted);
        assert_eq!(result.timed_out, None);
        assert_eq!(result.output, streamed);
        let helper = streamed.trim().parse::<i32>().unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while helper_running(helper) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the interrupted helper stopped");
        assert_eq!(run.ledger.entries().unwrap(), vec![]);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("staged.txt")).unwrap(),
            "first"
        );
        let mut ignore = |_: String| Box::pin(async {}) as BoxFuture<'static, ()>;
        let next = run
            .shell("printf ready", None, &CancellationToken::new(), &mut ignore)
            .await
            .unwrap();
        assert_eq!(next.exit_code, Some(0));
        assert_eq!(next.output, "ready");
    }

    #[tokio::test]
    async fn a_chatty_background_helper_does_not_extend_the_drain_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let mut ignore = |_: String| Box::pin(async {}) as BoxFuture<'static, ()>;
        let ran = runner(dir.path())
            .shell(
                "(while true; do echo tick; sleep 0.05; done) & exit 4",
                Some(Duration::from_secs(3)),
                &CancellationToken::new(),
                &mut ignore,
            )
            .await
            .unwrap();
        assert_eq!(ran.timed_out, None);
        assert_eq!(ran.exit_code, Some(4));
        assert!(ran.output.contains("tick"));
    }

    #[tokio::test]
    async fn an_exited_command_with_a_stalled_sink_keeps_its_status_without_a_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let mut stalled = |_: String| Box::pin(std::future::pending()) as BoxFuture<'static, ()>;
        let ran = tokio::time::timeout(
            Duration::from_secs(3),
            runner(dir.path()).shell(
                "printf ready; exit 4",
                None,
                &CancellationToken::new(),
                &mut stalled,
            ),
        )
        .await
        .expect("draining output must end even if the consumer stops")
        .unwrap();
        assert_eq!(ran.output, "ready");
        assert_eq!(ran.exit_code, Some(4));
        assert_eq!(ran.timed_out, None);
        assert!(!ran.interrupted);
    }

    #[tokio::test]
    async fn a_stalled_output_consumer_cannot_prevent_cancellation_or_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let run = runner(dir.path());
        for interrupt in [true, false] {
            let cancel = CancellationToken::new();
            let mut stalled = |_: String| {
                if interrupt {
                    cancel.cancel();
                }
                Box::pin(std::future::pending()) as BoxFuture<'static, ()>
            };
            let limit = Duration::from_secs(1);
            let ran = tokio::time::timeout(
                Duration::from_secs(5),
                run.shell(
                    "printf ready; exec sleep 10",
                    Some(limit),
                    &cancel,
                    &mut stalled,
                ),
            )
            .await
            .expect("a stalled consumer held the process open")
            .unwrap();
            assert_eq!(ran.output, "ready");
            assert_eq!(ran.interrupted, interrupt);
            assert_eq!(ran.timed_out, (!interrupt).then_some(limit));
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
