//! Starting pi as an owned child process.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use botd_provider::domain::ThreadId;
use botd_provider::{OwnedProcess, ProcessLedger, ProgramSpec, Stderr};
use tokio::process::ChildStdout;

use crate::transport::Transport;

/// How to start one instance's pi. Every process of the instance, a thread's
/// or a probe's, starts from the same value.
pub struct Spawn {
    pub program: PathBuf,
    /// The instance's whole environment, with the variables botd pins.
    pub env: Vec<(OsString, OsString)>,
    pub ledger: Arc<ProcessLedger>,
}

pub struct Started {
    pub process: OwnedProcess,
    pub transport: Arc<Transport>,
    pub stdout: ChildStdout,
}

impl Spawn {
    /// Starts pi with `args` in `cwd`, in a process group of its own recorded
    /// in the ledger. `extra` replaces variables of the same name.
    pub async fn start(
        &self,
        args: Vec<OsString>,
        cwd: &Path,
        thread: Option<ThreadId>,
        stderr: Stderr,
        extra: &[(OsString, OsString)],
    ) -> Result<Started, String> {
        let mut process = self.spawn(args, cwd, thread, stderr, extra).await?;
        let stdin = process.child_mut().stdin.take();
        let stdout = process.child_mut().stdout.take();
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            return Err("pi has no pipes".to_owned());
        };
        Ok(Started {
            process,
            transport: Arc::new(Transport::new(stdin)),
            stdout,
        })
    }

    pub async fn spawn(
        &self,
        args: Vec<OsString>,
        cwd: &Path,
        thread: Option<ThreadId>,
        stderr: Stderr,
        extra: &[(OsString, OsString)],
    ) -> Result<OwnedProcess, String> {
        let mut env = self.env.clone();
        env.retain(|(name, _)| !extra.iter().any(|(n, _)| n == name));
        env.extend(extra.iter().cloned());
        self.ledger
            .spawn(ProgramSpec {
                program: self.program.clone(),
                args,
                cwd: cwd.to_owned(),
                env,
                stderr,
                thread,
            })
            .await
            .map_err(|e| format!("{} did not start: {e}", self.program.display()))
    }
}
