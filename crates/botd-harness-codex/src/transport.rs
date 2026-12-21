//! One App Server process and its newline-delimited JSON RPC stream.
use std::sync::Arc;
use std::time::Duration;

use botd_harness::{HarnessError, OwnedProcess, ProcessLedger, ProgramSpec, Stderr};
use serde::{Deserialize, de::IgnoredAny};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::time::timeout;

const MAX_FRAME: usize = 4 * 1024 * 1024;
const WRITE_LIMIT: Duration = Duration::from_secs(10);

// Only the envelope belongs here. The driver needs the original JSON bytes
// to check the payload, including duplicate fields.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Frame {
    Request {
        id: u64,
        method: String,
        #[serde(rename = "params")]
        _params: Option<IgnoredAny>,
    },
    Notification {
        #[serde(rename = "emittedAtMs", default)]
        _timestamp: i64,
        method: String,
        #[serde(rename = "params")]
        _params: Option<IgnoredAny>,
    },
    Result {
        id: u64,
        #[serde(rename = "result")]
        _result: IgnoredAny,
    },
    Error {
        id: u64,
        #[serde(rename = "error")]
        _error: IgnoredAny,
    },
}

fn invalid() -> HarnessError {
    HarnessError::Failed("invalid Codex App Server frame".into())
}

fn parse(line: &str) -> Result<Frame, HarnessError> {
    if line.len() > MAX_FRAME || line.contains(['\r', '\n']) {
        return Err(invalid());
    }
    serde_json::from_str(line).map_err(|_| invalid())
}

struct Session {
    process: OwnedProcess,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    partial: Vec<u8>,
    last: u64,
    waiting: bool,
}

impl Session {
    async fn read(&mut self) -> Result<String, HarnessError> {
        loop {
            // Keep partial bytes across a cancelled receive, e.g. an interrupt
            // racing the next notification. Never commit a partial line on EOF.
            let bytes = self
                .output
                .fill_buf()
                .await
                .map_err(|_| HarnessError::SessionStopped)?;
            if bytes.is_empty() {
                return Err(HarnessError::SessionStopped);
            }
            let end = bytes.iter().position(|&b| b == b'\n');
            let len = end.unwrap_or(bytes.len());
            if self.partial.len() + len > MAX_FRAME {
                return Err(invalid());
            }
            self.partial.extend_from_slice(&bytes[..len]);
            self.output.consume(len + usize::from(end.is_some()));
            if end.is_some() {
                break;
            }
        }
        let line = String::from_utf8(std::mem::take(&mut self.partial)).map_err(|_| invalid())?;
        match parse(&line)? {
            Frame::Notification { method, .. } if !method.is_empty() => {}
            Frame::Result { id, .. } | Frame::Error { id, .. }
                if self.waiting && id == self.last =>
            {
                self.waiting = false;
            }
            // No server-initiated request can be answered by this transport.
            _ => return Err(invalid()),
        }
        Ok(line)
    }
}

pub(crate) struct Transport(Option<Session>);

impl Transport {
    pub(crate) async fn spawn(
        ledger: &Arc<ProcessLedger>,
        mut spec: ProgramSpec,
    ) -> Result<Self, HarnessError> {
        spec.stderr = Stderr::Discarded;
        let mut process = ledger
            .spawn(spec)
            .await
            .map_err(|_| HarnessError::Failed("could not start Codex App Server".into()))?;
        let child = process.child_mut();
        let input = child.stdin.take().ok_or(HarnessError::SessionStopped)?;
        let output = child.stdout.take().ok_or(HarnessError::SessionStopped)?;
        Ok(Self(Some(Session {
            process,
            input,
            output: BufReader::new(output),
            partial: Vec::new(),
            last: 0,
            waiting: false,
        })))
    }

    pub(crate) async fn send(&mut self, frame: &str) -> Result<(), HarnessError> {
        // A cancelled write may leave a partial command on the pipe. Drop the
        // process unless the complete line was written.
        let mut session = self.0.take().ok_or(HarnessError::SessionStopped)?;
        match parse(frame)? {
            Frame::Request { id, method, .. }
                if !session.waiting && id > session.last && !method.is_empty() =>
            {
                session.last = id;
                session.waiting = true;
            }
            Frame::Notification { method, .. } if !method.is_empty() => {}
            _ => return Err(invalid()),
        }
        timeout(WRITE_LIMIT, async {
            session.input.write_all(frame.as_bytes()).await?;
            session.input.write_all(b"\n").await
        })
        .await
        .map_err(|_| HarnessError::Failed("Codex App Server write timed out".into()))?
        .map_err(|_| HarnessError::SessionStopped)?;
        self.0 = Some(session);
        Ok(())
    }

    pub(crate) async fn receive(&mut self) -> Result<String, HarnessError> {
        let result = self
            .0
            .as_mut()
            .ok_or(HarnessError::SessionStopped)?
            .read()
            .await;
        if result.is_err() {
            self.0 = None;
        }
        result
    }

    pub(crate) async fn shutdown(&mut self) {
        if let Some(session) = self.0.take() {
            drop(session.input);
            session.process.terminate(Duration::from_millis(500)).await;
        }
    }
}

#[cfg(test)]
mod tests;
