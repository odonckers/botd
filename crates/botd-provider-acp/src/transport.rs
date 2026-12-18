//! JSON-RPC 2.0 over the agent's pipes, one object per line.
//!
//! The transport writes requests and notifications, matches responses to
//! the calls waiting on them, and hands everything else to the reader's
//! owner, which decides what an agent's notification or request means.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::process::ChildStdin;
use tokio::sync::oneshot;

use crate::wire::{Line, RpcError};

/// Why a call got no result.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CallError {
    /// The agent answered with an error.
    Rpc(RpcError),
    /// The agent's output ended, or its input is closed.
    Closed,
}

/// What an agent sent that is not the answer to a call.
#[derive(Debug)]
pub enum Inbound {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
}

type Waiter = oneshot::Sender<Result<Value, RpcError>>;

/// A call that was written and has not been answered.
pub struct Pending(oneshot::Receiver<Result<Value, RpcError>>);

impl Pending {
    pub async fn answer(self) -> Result<Value, CallError> {
        match self.0.await {
            Ok(Ok(result)) => Ok(result),
            Ok(Err(error)) => Err(CallError::Rpc(error)),
            Err(_) => Err(CallError::Closed),
        }
    }
}

pub struct Transport {
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    waiting: Mutex<BTreeMap<u64, Waiter>>,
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

    /// Writes a request and returns once it is written, with the handle to
    /// wait for its answer on.
    pub async fn send(&self, method: &str, params: Value) -> Result<Pending, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiting_map().insert(id, tx);
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.write(&request).await {
            self.waiting_map().remove(&id);
            return Err(e);
        }
        Ok(Pending(rx))
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, CallError> {
        self.send(method, params).await?.answer().await
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), CallError> {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    /// Answers a request of the agent's.
    pub async fn respond(&self, id: &Value, result: Value) -> Result<(), CallError> {
        self.write(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
            .await
    }

    pub async fn respond_error(
        &self,
        id: &Value,
        code: i64,
        message: &str,
    ) -> Result<(), CallError> {
        self.write(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message},
        }))
        .await
    }

    /// Settles the call a response line answers, or returns the line's
    /// notification or request. A line that is neither is dropped.
    pub fn route(&self, text: &str) -> Option<Inbound> {
        let line: Line = serde_json::from_str(text).ok()?;
        match (line.method, line.id) {
            (Some(method), Some(id)) => Some(Inbound::Request {
                id,
                method,
                params: line.params,
            }),
            (Some(method), None) => Some(Inbound::Notification {
                method,
                params: line.params,
            }),
            (None, Some(id)) => {
                let waiter = self.waiting_map().remove(&id.as_u64()?)?;
                let _ = waiter.send(match line.error {
                    Some(error) => Err(error),
                    None => Ok(line.result.unwrap_or(Value::Null)),
                });
                None
            }
            (None, None) => None,
        }
    }

    /// Ends every call still waiting, as the agent's output ended.
    pub fn fail_all(&self) {
        self.waiting_map().clear();
    }

    /// Closes the agent's input, which an ACP agent takes as its end.
    pub async fn close(&self) {
        self.stdin.lock().await.take();
    }

    fn waiting_map(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, Waiter>> {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
