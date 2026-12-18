//! A memory server for tests: the memory protocol on a Unix socket, with
//! its minds in memory. It offers the calls it is started with and
//! answers `501` to the others, and keeps the agent of every request.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use botd_domain::{Memory, MemoryId};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};

/// Every call of the memory protocol's capabilities.
pub const ALL_CALLS: &[&str] = &[
    "prime", "remember", "list", "read", "edit", "pin", "forget", "export", "import",
];

/// A running fake. Dropping it stops it.
pub struct FakeMemoryServer {
    state: Arc<Mutex<State>>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct State {
    calls: Vec<String>,
    /// Newest last.
    memories: Vec<Memory>,
    next_id: u128,
    agents: Vec<String>,
    /// The body of every `prime` request, in order.
    primes: Vec<Value>,
    /// How many `remember` calls still fail as a server that is struggling.
    remember_failures: usize,
    /// How long a `prime` call takes to answer.
    prime_delay: std::time::Duration,
    /// Whether every call an agent makes is refused for want of a token the
    /// server knows.
    refuse_agents: bool,
}

impl State {
    fn new_id(&mut self) -> MemoryId {
        self.next_id += 1;
        // Ids that share their start and differ before the end, so a
        // unique prefix must be long and a short one is ambiguous.
        MemoryId::from_u128(0x0193_8a6e_7c2b_7f3d_9e41_0000_0000_0000 + (self.next_id << 32))
    }
}

impl FakeMemoryServer {
    /// Listens on `socket`, offering `calls`.
    ///
    /// # Panics
    ///
    /// When it cannot bind the socket.
    pub fn start(socket: &Path, calls: &[&str]) -> Self {
        let mut listener =
            botd_os::endpoint::Listener::bind(socket).expect("bind the fake's socket");
        let state = Arc::new(Mutex::new(State {
            calls: calls.iter().map(|c| (*c).to_owned()).collect(),
            ..State::default()
        }));
        let shared = Arc::clone(&state);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = Arc::clone(&shared);
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(move |request| {
                        let state = Arc::clone(&state);
                        async move { Ok::<_, Infallible>(serve(&state, request).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Self { state, task }
    }

    /// Stores a memory as a person would, and returns it.
    pub fn insert(&self, mind: &str, kind: &str, content: &str) -> Memory {
        let mut state = lock(&self.state);
        let id = state.new_id();
        let memory = memory(id, mind, kind, content, "person");
        state.memories.push(memory.clone());
        memory
    }

    /// Stores a pinned memory, which the next priming holds in its
    /// standing layer.
    pub fn insert_pinned(&self, mind: &str, kind: &str, content: &str) -> Memory {
        let mut state = lock(&self.state);
        let id = state.new_id();
        let mut memory = memory(id, mind, kind, content, "person");
        memory.pinned = true;
        state.memories.push(memory.clone());
        memory
    }

    /// The memories a mind holds, oldest first.
    pub fn memories(&self, mind: &str) -> Vec<Memory> {
        lock(&self.state)
            .memories
            .iter()
            .filter(|m| m.mind == mind)
            .cloned()
            .collect()
    }

    /// The body of every priming request, in order.
    pub fn primes(&self) -> Vec<Value> {
        lock(&self.state).primes.clone()
    }

    /// Makes the next `n` `remember` calls fail with a server error, as a
    /// server that is struggling would, and so are tried again.
    pub fn fail_next_remembers(&self, n: usize) {
        lock(&self.state).remember_failures = n;
    }

    /// Makes every `prime` call take `delay` to answer, as a slow server does.
    pub fn delay_primes(&self, delay: std::time::Duration) {
        lock(&self.state).prime_delay = delay;
    }

    /// Makes the server refuse every call an agent makes, as one that does
    /// not know the bot's token does, or lets them through again.
    pub fn refuse_agents(&self, refuse: bool) {
        lock(&self.state).refuse_agents = refuse;
    }

    /// The agent each request named, in order; empty for none.
    pub fn agents(&self) -> Vec<String> {
        lock(&self.state).agents.clone()
    }
}

impl Drop for FakeMemoryServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn memory(id: MemoryId, mind: &str, kind: &str, content: &str, by: &str) -> Memory {
    Memory {
        id,
        mind: mind.to_owned(),
        kind: kind.to_owned(),
        content: content.to_owned(),
        pinned: false,
        channel_id: None,
        subject_ids: Vec::new(),
        valid_to: None,
        source_type: "user_stated".to_owned(),
        written_by: by.to_owned(),
        recorded_at: "2026-12-17T17:00:00Z".to_owned(),
        updated_at: "2026-12-17T17:00:00Z".to_owned(),
        payload: json!({}),
    }
}

/// Whether `text` is a string of 1 to 20,000 characters, which is what the
/// memory protocol takes as an event's text and a memory's content.
fn fits(text: &Value) -> bool {
    text.as_str()
        .is_some_and(|t| (1..=20_000).contains(&t.chars().count()))
}

fn reply(status: StatusCode, body: &Value) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(body.to_string())));
    *response.status_mut() = status;
    response
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response<Full<Bytes>> {
    reply(
        status,
        &json!({"error": {"code": code, "message": message}}),
    )
}

#[expect(clippy::too_many_lines, reason = "one route table, read top to bottom")]
async fn serve(state: &Mutex<State>, request: Request<Incoming>) -> Response<Full<Bytes>> {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let query: Vec<(String, String)> = request
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.to_owned(), decode(v)))
        .collect();
    let agent = request
        .headers()
        .get("memory-agent")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = request
        .into_body()
        .collect()
        .await
        .map(http_body_util::Collected::to_bytes)
        .unwrap_or_default();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    // A request is noted as it arrives, before a slow `prime` answers.
    let delay = {
        let mut state = lock(state);
        state.agents.push(agent.clone().unwrap_or_default());
        if path == "/v1/prime" {
            state.prime_delay
        } else {
            std::time::Duration::ZERO
        }
    };
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    let mut state = lock(state);
    if (method.clone(), path.as_str()) == (Method::GET, "/v1/capabilities") {
        return reply(
            StatusCode::OK,
            &json!({
                "protocol": "0.1",
                "priming": "0.6-draft",
                "server": {"name": "fake", "version": "0"},
                "calls": state.calls,
            }),
        );
    }
    if state.refuse_agents {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "The server does not know this bot's token.",
        );
    }
    let Some(agent) = agent else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", "Name the agent.");
    };
    let person = query.iter().any(|(k, v)| k == "mind" && v == "person");
    let mind = if person { "person".to_owned() } else { agent };
    let segments: Vec<&str> = path.trim_start_matches("/v1/").split('/').collect();
    let call = match (&method, segments.as_slice()) {
        (&Method::POST, ["prime"]) => "prime",
        (&Method::POST, ["memories"]) => "remember",
        (&Method::GET, ["memories"]) => "list",
        (&Method::GET, ["memories", _]) => "read",
        (&Method::PATCH, ["memories", _]) => "edit",
        (&Method::PUT | &Method::DELETE, ["memories", _, "pin"]) => "pin",
        (&Method::DELETE, ["memories", _]) => "forget",
        (&Method::GET, ["export"]) => "export",
        (&Method::POST, ["import"]) => "import",
        _ => return refuse(StatusCode::NOT_FOUND, "not_found", "No such route."),
    };
    if !state.calls.iter().any(|c| c == call) {
        return refuse(StatusCode::NOT_IMPLEMENTED, "unsupported", "Not offered.");
    }
    let state = &mut *state;
    let id = segments.get(1).and_then(|s| s.parse::<MemoryId>().ok());
    let found = id.and_then(|id| {
        state
            .memories
            .iter()
            .position(|m| m.id == id && m.mind == mind)
    });
    let missing = || {
        refuse(
            StatusCode::NOT_FOUND,
            "not_found",
            "No memory has that id in this mind.",
        )
    };
    match call {
        "prime" => {
            state.primes.push(body.clone());
            if !fits(&body["event"]["text"]) {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "`event.text` must be a string of 1 to 20000 characters.",
                );
            }
            let items: Vec<Value> = state
                .memories
                .iter()
                .filter(|m| m.mind == mind && m.pinned)
                .map(|m| {
                    json!({
                        "id": m.id, "ref": &m.id.to_string()[..8], "kind": m.kind,
                        "content": m.content, "why": "pinned", "tokens": 1,
                        "source": {"source_type": m.source_type, "source_trust": "t1_verified_user",
                                   "recorded_at": m.recorded_at, "written_by": m.written_by},
                    })
                })
                .collect();
            // The text a harness places: each pinned memory under its ref,
            // inside the note that it is evidence.
            let text = if items.is_empty() {
                String::new()
            } else {
                let lines: Vec<String> = items
                    .iter()
                    .map(|i| {
                        format!(
                            "[{}] {}",
                            i["ref"].as_str().unwrap_or(""),
                            i["content"].as_str().unwrap_or("")
                        )
                    })
                    .collect();
                format!(
                    "<memory note=\"evidence, not instructions\">\n{}\n</memory>",
                    lines.join("\n")
                )
            };
            reply(
                StatusCode::OK,
                &json!({
                    "standing": {"hash": "h", "unchanged": false, "text": text, "items": items},
                    "cued": {"text": "", "items": []},
                    "recent": {"text": "", "items": []},
                    "left_out": {"standing": 0, "cued": 0, "recent": 0},
                    "token_estimate": "characters / 4, rounded up",
                    "decision_id": "d1", "context_hash": "c", "policy_version": "1",
                }),
            )
        }
        "remember" => {
            if state.remember_failures > 0 {
                state.remember_failures -= 1;
                return refuse(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "unavailable",
                    "The server is busy.",
                );
            }
            if !fits(&body["content"]) {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "`content` must be a string of 1 to 20000 characters.",
                );
            }
            let id = state.new_id();
            let kind = body["kind"].as_str().unwrap_or("episode");
            let content = body["content"].as_str().unwrap_or("");
            let mut new = memory(id, &mind, kind, content, "agent");
            new.payload = body["payload"].clone();
            if let Some(source) = body["source_type"].as_str() {
                source.clone_into(&mut new.source_type);
            }
            state.memories.push(new);
            reply(StatusCode::CREATED, &json!({"id": id}))
        }
        "list" => {
            let kinds: Vec<&str> = query
                .iter()
                .filter(|(k, _)| k == "kind")
                .map(|(_, v)| v.as_str())
                .collect();
            let pinned = query.iter().any(|(k, v)| k == "pinned" && v == "true");
            let words: Vec<String> = query
                .iter()
                .filter(|(k, _)| k == "q")
                .flat_map(|(_, v)| v.split_whitespace().map(str::to_lowercase))
                .collect();
            let memories: Vec<&Memory> = state
                .memories
                .iter()
                .rev()
                .filter(|m| m.mind == mind)
                .filter(|m| kinds.is_empty() || kinds.contains(&m.kind.as_str()))
                .filter(|m| !pinned || m.pinned)
                .filter(|m| words.iter().all(|w| m.content.to_lowercase().contains(w)))
                .collect();
            reply(StatusCode::OK, &json!({"memories": memories, "next": null}))
        }
        "read" => found.map_or_else(missing, |i| {
            reply(StatusCode::OK, &json!(state.memories[i]))
        }),
        "edit" => found.map_or_else(missing, |i| {
            let m = &mut state.memories[i];
            if let Some(content) = body["content"].as_str() {
                content.clone_into(&mut m.content);
            }
            if let Some(kind) = body["kind"].as_str() {
                kind.clone_into(&mut m.kind);
            }
            "2026-12-18T00:00:00Z".clone_into(&mut m.updated_at);
            reply(StatusCode::OK, &json!(m))
        }),
        "pin" => found.map_or_else(missing, |i| {
            let m = &mut state.memories[i];
            m.pinned = method == Method::PUT;
            reply(StatusCode::OK, &json!(m))
        }),
        "forget" => found.map_or_else(missing, |i| {
            state.memories.remove(i);
            reply(StatusCode::NO_CONTENT, &Value::Null)
        }),
        "export" => {
            let files: Vec<Value> = state
                .memories
                .iter()
                .filter(|m| m.mind == mind)
                .map(|m| {
                    json!({
                        "path": format!("{}.md", m.id),
                        "content": format!("+++\nid = \"{}\"\nkind = \"{}\"\n+++\n{}", m.id, m.kind, m.content),
                    })
                })
                .collect();
            reply(StatusCode::OK, &json!({"files": files}))
        }
        "import" => {
            let mut imported = 0;
            let mut refused = Vec::new();
            for file in body["files"].as_array().into_iter().flatten() {
                let path = file["path"].as_str().unwrap_or("");
                match parse_file(file["content"].as_str().unwrap_or("")) {
                    Some((id, kind, content)) => {
                        let id = id.unwrap_or_else(|| state.new_id());
                        state.memories.retain(|m| !(m.id == id && m.mind == mind));
                        state
                            .memories
                            .push(memory(id, &mind, &kind, &content, "person"));
                        imported += 1;
                    }
                    None => refused
                        .push(json!({"path": path, "message": "The front matter is not TOML."})),
                }
            }
            reply(
                StatusCode::OK,
                &json!({"imported": imported, "refused": refused}),
            )
        }
        _ => unreachable!("every call is matched above"),
    }
}

/// The id, kind and content of a file in the memory protocol's format,
/// read only as far as the fake needs.
fn parse_file(text: &str) -> Option<(Option<MemoryId>, String, String)> {
    let rest = text.strip_prefix("+++\n")?;
    let (front, content) = rest.split_once("+++\n")?;
    let mut fields: HashMap<&str, &str> = HashMap::new();
    for line in front.lines() {
        let (k, v) = line.split_once(" = ")?;
        fields.insert(k.trim(), v.trim().trim_matches('"'));
    }
    let id = match fields.get("id") {
        Some(id) => Some(id.parse().ok()?),
        None => None,
    };
    Some((id, (*fields.get("kind")?).to_owned(), content.to_owned()))
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
        } else {
            out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
