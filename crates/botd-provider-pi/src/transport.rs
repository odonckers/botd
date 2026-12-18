//! pi's RPC records over the process's pipes, strictly framed: one JSON
//! object per line, split on LF only. A record may hold U+2028 or U+2029,
//! which a reader that splits on Unicode line breaks would cut in two.
//!
//! The transport writes commands with an `id`, settles the call waiting on
//! each response, and hands every other record to the reader's owner.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::oneshot;

use crate::wire::{Frame, Response};

/// Why a call got no result.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CallError {
    /// pi answered that the command failed.
    Refused(String),
    /// pi's output ended, or its input is closed.
    Closed,
}

type Waiter = oneshot::Sender<Response>;

/// A command that was written and has not been answered.
pub struct Pending(oneshot::Receiver<Response>);

impl Pending {
    pub async fn answer(self) -> Result<Value, CallError> {
        match self.0.await {
            Ok(Response {
                success: true,
                data,
                ..
            }) => Ok(data),
            Ok(response) => Err(CallError::Refused(
                response
                    .error
                    .unwrap_or_else(|| "the command failed".to_owned()),
            )),
            Err(_) => Err(CallError::Closed),
        }
    }
}

pub struct Transport {
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    waiting: Mutex<BTreeMap<String, Waiter>>,
    next_id: AtomicU64,
}

impl Transport {
    pub fn new(stdin: ChildStdin) -> Self {
        Self {
            stdin: tokio::sync::Mutex::new(Some(stdin)),
            waiting: Mutex::new(BTreeMap::new()),
            next_id: AtomicU64::new(1),
        }
    }

    async fn write(&self, value: &Value) -> Result<(), CallError> {
        let mut line = value.to_string();
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        let pipe = stdin.as_mut().ok_or(CallError::Closed)?;
        if pipe.write_all(line.as_bytes()).await.is_err() || pipe.flush().await.is_err() {
            return Err(CallError::Closed);
        }
        Ok(())
    }

    /// Writes `command` with a fresh `id` and returns once it is written,
    /// with the handle to wait for its response on.
    pub async fn send(&self, mut command: Value) -> Result<Pending, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        command["id"] = Value::String(id.clone());
        let (tx, rx) = oneshot::channel();
        self.waiting_map().insert(id.clone(), tx);
        if let Err(e) = self.write(&command).await {
            self.waiting_map().remove(&id);
            return Err(e);
        }
        Ok(Pending(rx))
    }

    pub async fn call(&self, command: Value) -> Result<Value, CallError> {
        self.send(command).await?.answer().await
    }

    /// Writes a record that is no command and has no response.
    pub async fn reply(&self, record: Value) -> Result<(), CallError> {
        self.write(&record).await
    }

    /// Settles the call a response answers, or returns the record. A line
    /// that is not a record, and a response nothing waits on, is dropped.
    pub fn route(&self, line: &[u8]) -> Option<Frame> {
        match serde_json::from_slice::<Frame>(line).ok()? {
            Frame::Response(response) => {
                let waiter = self.waiting_map().remove(response.id.as_deref()?)?;
                let _ = waiter.send(response);
                None
            }
            frame => Some(frame),
        }
    }

    /// Ends every call still waiting, as pi's output ended.
    pub fn fail_all(&self) {
        self.waiting_map().clear();
    }

    /// Closes pi's input, which asks it to finish and exit.
    pub async fn close(&self) {
        self.stdin.lock().await.take();
    }

    fn waiting_map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Waiter>> {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// pi's output, a record at a time.
pub struct Reader(BufReader<ChildStdout>);

impl Reader {
    pub fn new(stdout: ChildStdout) -> Self {
        Self(BufReader::new(stdout))
    }

    /// The next record that is not a response, or `None` when pi's output
    /// ends, which also ends every call still waiting. Responses settle
    /// their calls on the way.
    pub async fn next(&mut self, transport: &Transport) -> Option<Frame> {
        let mut line = Vec::new();
        loop {
            line.clear();
            match self.0.read_until(b'\n', &mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            // LF ends a record, and a CR before it belongs to the framing.
            let record = line.strip_suffix(b"\n").unwrap_or(&line);
            let record = record.strip_suffix(b"\r").unwrap_or(record);
            if let Some(frame) = transport.route(record) {
                return Some(frame);
            }
        }
        transport.fail_all();
        None
    }
}
