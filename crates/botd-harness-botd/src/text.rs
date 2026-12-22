//! Stateless, one-request text completion for reviewed proposals. This path
//! has no session, host tools, credential lookup, redirects or retry loop.

use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};

use botd_loop::{Api, Message, wire};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::net::UnixStream;

const INSTRUCTION: &str = "Answer the user's request in plain text. You have no tools, workspace or memory. Do not claim to have performed actions.";
const MAX_RESPONSE: usize = 64 * 1024;

/// One trusted, private Unix endpoint. Restart to trust a replacement.
#[derive(Clone)]
pub struct TextWorker {
    path: PathBuf,
    identity: (u64, u64),
    model: String,
}

fn identity(path: &Path) -> Option<(u64, u64)> {
    let owner = rustix::process::geteuid().as_raw();
    if !path.is_absolute() || std::fs::canonicalize(path).ok()? != path {
        return None;
    }
    let dir = path.parent()?.symlink_metadata().ok()?;
    let socket = path.symlink_metadata().ok()?;
    (dir.is_dir()
        && dir.uid() == owner
        && dir.mode() & 0o777 == 0o700
        && socket.file_type().is_socket()
        && socket.uid() == owner
        && matches!(socket.mode() & 0o777, 0o600 | 0o700))
    .then_some((socket.dev(), socket.ino()))
}

impl TextWorker {
    /// The application must configure both values explicitly.
    pub fn new(path: PathBuf, model: String) -> Option<Self> {
        if !(1..=128).contains(&model.len())
            || !model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-:/".contains(&c))
        {
            return None;
        }
        Some(Self {
            identity: identity(&path)?,
            path,
            model,
        })
    }

    /// Called under the daemon's deadline and live authorization monitor.
    pub async fn answer(&self, prompt: String) -> Option<String> {
        if identity(&self.path)? != self.identity {
            return None;
        }
        let stream = UnixStream::connect(&self.path).await.ok()?;
        if stream.peer_cred().ok()?.uid() != rustix::process::geteuid().as_raw()
            || identity(&self.path)? != self.identity
        {
            return None;
        }
        let mut body = wire::request_body(
            Api::Openai,
            &self.model,
            INSTRUCTION,
            &[Message::User { text: prompt }],
            &[],
            false,
        );
        body["max_tokens"] = 2048.into();
        let request = Request::post("/v1/chat/completions")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("connection", "close")
            .body(Full::new(Bytes::from(serde_json::to_vec(&body).ok()?)))
            .ok()?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .ok()?;
        // Drive HTTP in this future. Cancellation drops the socket too.
        let exchange = async {
            let response = sender.send_request(request).await.ok()?;
            if response.status() != StatusCode::OK {
                return None;
            }
            let bytes = Limited::new(response.into_body(), MAX_RESPONSE)
                .collect()
                .await
                .ok()?
                .to_bytes();
            decode(&bytes, &self.model)
        };
        tokio::pin!(exchange);
        tokio::select! {
            answer = &mut exchange => answer,
            _ = connection => exchange.await,
        }
    }
}

#[derive(Deserialize)]
struct Completion {
    model: String,
    choices: [Choice; 1],
}
#[derive(Deserialize)]
struct Choice {
    finish_reason: String,
    message: Assistant,
}
#[derive(Deserialize)]
struct Assistant {
    role: String,
    content: String,
    tool_calls: Option<()>,
    function_call: Option<()>,
}

fn decode(bytes: &[u8], expected: &str) -> Option<String> {
    let Completion {
        model,
        choices: [choice],
    } = serde_json::from_slice(bytes).ok()?;
    let reply = choice.message;
    let answer = reply.content;
    (model == expected
        && choice.finish_reason == "stop"
        && reply.role == "assistant"
        && reply.tool_calls.is_none()
        && reply.function_call.is_none()
        && answer.len() <= 8192
        && !answer.trim().is_empty()
        && answer
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\t')))
    .then_some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accept_only_one_finished_assistant_message_without_actions() {
        let good = json!({"model":"approved","choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"response"}}]});
        let parse =
            |value: &serde_json::Value| decode(&serde_json::to_vec(value).unwrap(), "approved");
        assert_eq!(parse(&good).as_deref(), Some("response"));
        for (key, value) in [
            ("role", json!("user")),
            ("tool_calls", json!([])),
            ("function_call", json!({})),
            ("content", json!("\u{1b}")),
            ("content", json!("x".repeat(8193))),
        ] {
            let mut bad = good.clone();
            bad["choices"][0]["message"][key] = value;
            assert!(parse(&bad).is_none());
        }
        let mut mismatch = good.clone();
        mismatch["model"] = json!("unexpected");
        assert!(parse(&mismatch).is_none());
        mismatch.as_object_mut().unwrap().remove("model");
        assert!(parse(&mismatch).is_none());
        let mut incomplete = good;
        incomplete["choices"][0]["finish_reason"] = json!("length");
        assert!(parse(&incomplete).is_none());
    }

    #[tokio::test]
    async fn replacement_socket_never_receives_an_approved_prompt() {
        use std::os::unix::{fs::PermissionsExt as _, net::UnixListener};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("model.sock");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let _first = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let worker = TextWorker::new(path.clone(), "lab".into()).unwrap();
        std::fs::rename(&path, dir.path().join("old")).unwrap();
        let replacement = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        replacement.set_nonblocking(true).unwrap();
        assert!(worker.answer("private".into()).await.is_none());
        assert_eq!(
            replacement.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
