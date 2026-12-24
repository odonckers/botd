//! One App Server process and its newline-delimited JSON RPC stream.
use std::sync::Arc;
use std::time::Duration;

use botd_harness::{HarnessError, OwnedProcess, ProcessLedger, ProgramSpec, Stderr};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::time::timeout;

mod fixture;
mod payload;
pub(crate) use fixture::{Decision, FilePolicy, Incoming, Prompt};
use payload::Payload;

const MAX_FRAME: usize = 4 * 1024 * 1024;
const WRITE_LIMIT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Frame {
    Request {
        id: u64,
        method: String,
        #[serde(rename = "params")]
        _params: Option<Payload>,
    },
    TextRequest {
        #[serde(rename = "id")]
        _id: String,
        method: String,
        #[serde(rename = "params")]
        _params: Payload,
    },
    Notification {
        #[serde(rename = "emittedAtMs", default)]
        _timestamp: i64,
        method: String,
        #[serde(rename = "params")]
        _params: Option<Payload>,
    },
    Result {
        id: u64,
        #[serde(rename = "result")]
        _result: Payload,
    },
    Error {
        id: u64,
        #[serde(rename = "error")]
        _error: Payload,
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

enum Mode<'a> {
    Ordinary,
    Commands,
    Interrupt,
    File(&'a str, &'a str, FilePolicy),
    Pending,
}

struct Session {
    process: OwnedProcess,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    partial: Vec<u8>,
    last: u64,
    waiting: bool,
    callbacks: fixture::Calls,
}

impl Session {
    async fn read(&mut self, context: Mode<'_>) -> Result<Incoming, HarnessError> {
        if matches!(context, Mode::Pending) != self.callbacks.pending() {
            return Err(invalid());
        }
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
            Frame::Notification { method, .. } if !method.is_empty() => {
                if matches!(context, Mode::Pending)
                    && matches!(
                        method.as_str(),
                        "serverRequest/resolved"
                            | "turn/completed"
                            | "turn/started"
                            | "thread/closed"
                            | "thread/deleted"
                            | "thread/archived"
                            | "item/completed"
                            | "error"
                    )
                {
                    return Err(invalid());
                }
            }
            Frame::Result { id, .. } | Frame::Error { id, .. }
                if self.waiting && id == self.last =>
            {
                self.waiting = false;
            }
            Frame::Request { method, .. } | Frame::TextRequest { method, .. }
                if matches!(
                    (&context, self.waiting),
                    (Mode::Commands, false) | (Mode::Interrupt, true)
                ) && method == "item/commandExecution/requestApproval" => {}
            Frame::Request { .. } if !self.waiting => {
                let Mode::File(thread, turn, policy) = context else {
                    return Err(invalid());
                };
                return self.callbacks.begin(&line, thread, turn, policy);
            }
            _ => return Err(invalid()),
        }
        Ok(Incoming::Frame(line))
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
            callbacks: fixture::Calls::default(),
        })))
    }

    pub(crate) async fn send(&mut self, frame: &str) -> Result<(), HarnessError> {
        // A cancelled write may leave a partial command on the pipe. Drop the
        // process unless the complete line was written.
        let mut session = self.0.take().ok_or(HarnessError::SessionStopped)?;
        if session.callbacks.pending() {
            return Err(invalid());
        }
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
        self.write(session, frame).await
    }

    async fn write(&mut self, mut session: Session, frame: &str) -> Result<(), HarnessError> {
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
        self.receive_frame(Mode::Ordinary).await
    }

    pub(crate) async fn receive_command(&mut self) -> Result<String, HarnessError> {
        self.receive_frame(Mode::Commands).await
    }

    // A sibling thread can request review while an interrupt is in flight.
    // Reading it must leave the outstanding client request intact.
    pub(crate) async fn receive_interrupt(&mut self) -> Result<String, HarnessError> {
        self.receive_frame(Mode::Interrupt).await
    }

    pub(crate) async fn receive_pending(&mut self) -> Result<String, HarnessError> {
        self.receive_frame(Mode::Pending).await
    }

    async fn receive_frame(&mut self, mode: Mode<'_>) -> Result<String, HarnessError> {
        match self.next(mode).await? {
            Incoming::Frame(line) => Ok(line),
            Incoming::Approval(_) => Err(invalid()),
        }
    }

    async fn next(&mut self, context: Mode<'_>) -> Result<Incoming, HarnessError> {
        let result = self
            .0
            .as_mut()
            .ok_or(HarnessError::SessionStopped)?
            .read(context)
            .await;
        if result.is_err() {
            self.0 = None;
        }
        result
    }

    // A queued withdrawal, even a partial one, takes precedence over a decision.
    fn answering(&mut self) -> Result<Session, HarnessError> {
        let mut session = self.0.take().ok_or(HarnessError::SessionStopped)?;
        if !session.partial.is_empty()
            || !session.output.buffer().is_empty()
            || !matches!(session.process.child_mut().try_wait(), Ok(None))
        {
            return Err(HarnessError::SessionStopped);
        }
        Ok(session)
    }

    pub(crate) async fn answer_command(&mut self, reply: &str) -> Result<(), HarnessError> {
        let session = self.answering()?;
        if session.waiting || session.callbacks.pending() {
            return Err(invalid());
        }
        self.write(session, reply).await
    }

    pub(crate) async fn answer_file(
        &mut self,
        prompt: Prompt,
        decision: Decision,
        perform: impl FnOnce(&str) -> std::io::Result<String>,
    ) -> Result<(), HarnessError> {
        let path = prompt.path().to_owned();
        self.answer_file_with(prompt, decision, || std::future::ready(perform(&path)))
            .await
    }

    pub(crate) async fn answer_file_with<F: Future<Output = std::io::Result<String>>>(
        &mut self,
        prompt: Prompt,
        decision: Decision,
        perform: impl FnOnce() -> F,
    ) -> Result<(), HarnessError> {
        let mut session = self.answering()?;
        let frame = session
            .callbacks
            .resolve(&prompt, &decision, perform)
            .await?;
        self.write(session, &frame).await
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn stop_fixture(&mut self) {
        self.0
            .as_mut()
            .unwrap()
            .process
            .child_mut()
            .start_kill()
            .unwrap();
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
