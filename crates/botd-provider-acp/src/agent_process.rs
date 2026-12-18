//! Starting an agent as an owned child process and pumping its output.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use botd_provider::domain::ThreadId;
use botd_provider::{OwnedProcess, ProcessLedger, ProgramSpec, Stderr};
use tokio::io::{AsyncBufReadExt as _, BufReader, Lines};
use tokio::process::ChildStdout;

use crate::transport::{Inbound, Transport};
use crate::wire::METHOD_NOT_FOUND;

/// How to start one instance's agent. Every process of the instance, a
/// thread's or a discovery's, starts from the same value.
pub struct Spawn {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// The instance's whole environment, profile variables included.
    pub env: Vec<(OsString, OsString)>,
    pub ledger: Arc<ProcessLedger>,
}

pub struct Started {
    pub process: OwnedProcess,
    pub transport: Arc<Transport>,
    pub stdout: ChildStdout,
}

impl Spawn {
    /// Starts the agent in `cwd`, in a process group of its own recorded in
    /// the ledger. `extra` replaces variables of the same name.
    pub async fn start(
        &self,
        cwd: &Path,
        thread: Option<ThreadId>,
        stderr: Stderr,
        extra: &[(OsString, OsString)],
    ) -> Result<Started, String> {
        let mut env = self.env.clone();
        env.retain(|(name, _)| !extra.iter().any(|(n, _)| n == name));
        env.extend(extra.iter().cloned());
        let mut process = self
            .ledger
            .spawn(ProgramSpec {
                program: self.program.clone(),
                args: self.args.clone(),
                cwd: cwd.to_owned(),
                env,
                stderr,
                thread,
            })
            .await
            .map_err(|e| format!("{} did not start: {e}", self.program.display()))?;
        let stdin = process.child_mut().stdin.take();
        let stdout = process.child_mut().stdout.take();
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            return Err("the agent has no pipes".to_owned());
        };
        Ok(Started {
            process,
            transport: Arc::new(Transport::new(stdin)),
            stdout,
        })
    }
}

/// The agent's output, a line at a time.
pub struct Reader(Lines<BufReader<ChildStdout>>);

impl Reader {
    pub fn new(stdout: ChildStdout) -> Self {
        Self(BufReader::new(stdout).lines())
    }

    /// The next notification or request of the agent's, or `None` when its
    /// output ends, which also ends every call still waiting. Responses
    /// settle their calls on the way.
    pub async fn next(&mut self, transport: &Transport) -> Option<Inbound> {
        while let Ok(Some(text)) = self.0.next_line().await {
            if let Some(inbound) = transport.route(&text) {
                return Some(inbound);
            }
        }
        transport.fail_all();
        None
    }
}

/// Declines a request botd has no method for. botd advertises no client
/// capability, so a well-behaved agent sends none.
pub async fn decline(transport: &Transport, inbound: Inbound) {
    if let Inbound::Request { id, method, .. } = inbound {
        let _ = transport
            .respond_error(&id, METHOD_NOT_FOUND, &format!("botd has no {method}"))
            .await;
    }
}
