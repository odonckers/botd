//! A turn against a local OpenAI-compatible server, run by a host that knows
//! nothing of botd: the loop asks, the host runs the tool, the loop asks
//! again and the turn ends on the answer.

use std::fmt::Write as _;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use bitloop::{
    Api, Conversation, Event, Host, Message, Provider, Stop, ToolCall, ToolDef, run_turn,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// Answers each chat request with the next stream of `replies`, and keeps
/// the request bodies.
async fn serve(replies: Vec<String>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    tokio::spawn(async move {
        for reply in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let body = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                let length: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .map_or(0, |v| v.trim().parse().unwrap());
                if buf.len() >= end + 4 + length {
                    break buf[end + 4..end + 4 + length].to_vec();
                }
            };
            log.lock()
                .unwrap()
                .push(serde_json::from_slice(&body).unwrap());
            let head =
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(reply.as_bytes()).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });
    (format!("http://{addr}/v1"), seen)
}

fn sse(chunks: &[Value]) -> String {
    let mut body = String::new();
    for chunk in chunks {
        let _ = write!(body, "data: {chunk}\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    body
}

/// A host with one tool, `clock`, that records what the turn does.
#[derive(Default)]
struct Clock {
    events: Mutex<Vec<Event>>,
    calls: Mutex<Vec<String>>,
}

impl Host for Clock {
    fn model(&self) -> Result<String, Stop> {
        Ok("small".to_owned())
    }

    fn steered(&self, _close: bool) -> Vec<String> {
        Vec::new()
    }

    fn event(&self, event: Event) -> impl Future<Output = ()> + Send {
        self.events.lock().unwrap().push(event);
        ready(())
    }

    fn call_tool(
        &self,
        _step: usize,
        _n: usize,
        call: &ToolCall,
    ) -> impl Future<Output = Result<(String, bool), Stop>> + Send {
        self.calls.lock().unwrap().push(call.name.clone());
        ready(Ok(("It is noon.".to_owned(), false)))
    }
}

#[tokio::test]
async fn a_turn_runs_a_tool_call_and_ends_on_the_answer_with_no_botd_code() {
    let (url, seen) = serve(vec![
        sse(&[
            json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "clock", "arguments": "{}"}}]}}]}),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 20, "completion_tokens": 5}}),
        ]),
        sse(&[
            json!({"choices": [{"index": 0, "delta": {"content": "Noon."}}]}),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 30, "completion_tokens": 2}}),
        ]),
    ])
    .await;
    let provider = Provider::new(Api::Openai, url, None, reqwest::Client::new());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chat.jsonl");
    let mut chat = Conversation::create(path.clone(), "chat", "phone").unwrap();
    let tools = [ToolDef {
        name: "clock".to_owned(),
        description: "The time.".to_owned(),
        parameters: json!({"type": "object", "properties": {}}),
    }];
    let host = Clock::default();

    run_turn(
        &provider,
        &host,
        &mut chat,
        "Be brief.",
        &tools,
        "What time is it?".to_owned(),
        "turn-1",
        &CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(*host.calls.lock().unwrap(), ["clock"]);
    let events = host.events.lock().unwrap();
    assert!(events.contains(&Event::Text {
        step: 2,
        text: "Noon.".to_owned()
    }));
    assert!(events.iter().any(|e| matches!(
        e,
        Event::Usage(u) if u.input_tokens == 50 && u.output_tokens == 7
    )));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["model"], "small");
    let second = requests[1]["messages"].as_array().unwrap();
    assert!(
        second
            .iter()
            .any(|m| m["role"] == "tool" && m["content"] == "It is noon.")
    );
    // The conversation is on disk and reads back the same.
    let again = Conversation::open(path).unwrap();
    assert_eq!(again.context(), chat.context());
    assert!(matches!(
        again.context().last(),
        Some(Message::Assistant { text, .. }) if text == "Noon."
    ));
}
