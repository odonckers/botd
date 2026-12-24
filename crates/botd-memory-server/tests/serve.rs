//! A tiny server built on the package, as a client sees it through the
//! socket.

use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use botd_memory_server::body::RememberBody;
use botd_memory_server::curation::{ListQuery, Page};
use botd_memory_server::memory::{Kind, Mind, SourceType, WrittenBy};
use botd_memory_server::priming::{Item, Layers, PrimeRequest, refs};
use botd_memory_server::{ApiError, BindError, Call, Server, ServerInfo, Socket, serve};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Remembers facts in a list and cues every one. It offers no curation.
#[derive(Default)]
struct Notes {
    facts: Mutex<Vec<(Mind, Uuid, String)>>,
}

impl Server for Notes {
    fn prime(&self, agent: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError> {
        let facts = self.facts.lock().unwrap();
        let mine: Vec<_> = facts.iter().filter(|(mind, ..)| mind == agent).collect();
        // Two ids made in one millisecond share their first eight digits,
        // so refs come from `refs`, which keeps each one unique.
        let refs = refs(&mine.iter().map(|(_, id, _)| *id).collect::<Vec<_>>());
        let cued = mine
            .into_iter()
            .map(|(mind, id, content)| Item {
                id: *id,
                reference: refs[id].clone(),
                kind: Kind::Fact,
                content: content.clone(),
                why: "matches_event",
                source_type: SourceType::UserStated,
                written_by: WrittenBy::Agent,
                recorded_at: OffsetDateTime::UNIX_EPOCH,
                mind: mind.clone(),
                valid_to: None,
                overdue: false,
            })
            .collect();
        Ok(Layers::fit(request.budget, Vec::new(), cued, Vec::new()))
    }

    fn remember(&self, agent: &Mind, body: RememberBody) -> Result<Uuid, ApiError> {
        let id = Uuid::now_v7();
        self.facts
            .lock()
            .unwrap()
            .push((agent.clone(), id, body.content.0));
        Ok(id)
    }
}

/// Offers `list` alone, and answers it with the mind it was asked for.
struct Lister;

impl Server for Lister {
    const CALLS: &'static [Call] = &[Call::List];

    fn prime(&self, _: &Mind, request: &PrimeRequest) -> Result<Layers, ApiError> {
        Ok(Layers::fit(
            request.budget,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ))
    }

    fn remember(&self, _: &Mind, _: RememberBody) -> Result<Uuid, ApiError> {
        Ok(Uuid::nil())
    }

    fn list(&self, mind: &Mind, query: &ListQuery) -> Result<Page, ApiError> {
        Ok(Page {
            memories: Vec::new(),
            next: Some(format!("{}:{}", mind.as_str(), query.limit)),
        })
    }
}

const INFO: ServerInfo = ServerInfo {
    name: "notes",
    version: "1.2.3",
    policy_version: "notes.v1",
};

struct Running {
    _dir: tempfile::TempDir,
    socket: PathBuf,
    runtime: tokio::runtime::Runtime,
    stop: Option<oneshot::Sender<()>>,
}

impl Running {
    fn start(server: impl Server) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("run").join("memory.sock");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let bound = {
            let _guard = runtime.enter();
            Socket::bind(&socket).unwrap()
        };
        let (stop, stopped) = oneshot::channel();
        runtime.spawn(serve(server, INFO, bound, async {
            let _ = stopped.await;
        }));
        Self {
            _dir: dir,
            socket,
            runtime,
            stop: Some(stop),
        }
    }

    fn call(&self, method: &str, path: &str, agent: Option<&str>, body: &Value) -> (u16, Value) {
        call(&self.socket, method, path, agent, body)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Running {
    fn stop(&mut self) {
        let Some(stop) = self.stop.take() else { return };
        let _ = stop.send(());
        let start = std::time::Instant::now();
        while self.socket.exists() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "shutdown stalled"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

fn call(
    socket: &Path,
    method: &str,
    path: &str,
    agent: Option<&str>,
    body: &Value,
) -> (u16, Value) {
    let mut stream = UnixStream::connect(socket).unwrap();
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let agent = agent
        .map(|a| format!("memory-agent: {a}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n{agent}\
         content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head[9..12].parse().unwrap();
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(body).unwrap()
    };
    (status, body)
}

#[test]
fn a_server_that_offers_no_curation_answers_501_and_leaves_it_out_of_capabilities() {
    let notes = Running::start(Notes::default());
    let (status, capabilities) = notes.call("GET", "/v1/capabilities", None, &Value::Null);
    assert_eq!(status, 200);
    assert_eq!(
        capabilities,
        json!({
            "protocol": "0.1",
            "priming": "0.6-draft",
            "server": {"name": "notes", "version": "1.2.3"},
            "calls": ["prime", "remember"],
        })
    );
    let id = Uuid::now_v7();
    for (method, path) in [
        ("GET", "/v1/memories".to_owned()),
        ("GET", format!("/v1/memories/{id}")),
        ("PATCH", format!("/v1/memories/{id}")),
        ("PUT", format!("/v1/memories/{id}/pin")),
        ("DELETE", format!("/v1/memories/{id}/pin")),
        ("DELETE", format!("/v1/memories/{id}")),
        ("GET", "/v1/export".to_owned()),
        ("POST", "/v1/import".to_owned()),
    ] {
        let (status, answer) = notes.call(method, &path, Some("scout"), &json!({}));
        assert_eq!(status, 501, "{method} {path}: {answer}");
        assert_eq!(answer["error"]["code"], "unsupported", "{method} {path}");
    }
    let (status, answer) = notes.call("GET", "/v1/nothing", Some("scout"), &Value::Null);
    assert_eq!(
        (status, &answer["error"]["code"]),
        (404, &json!("not_found"))
    );
}

#[test]
fn remembered_items_come_back_rendered_hashed_and_under_a_decision() {
    let notes = Running::start(Notes::default());
    let (status, created) = notes.call(
        "POST",
        "/v1/memories",
        Some("scout"),
        &json!({"content": "The gate sticks & needs oil.", "kind": "fact"}),
    );
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().unwrap();

    let (status, answer) = notes.call(
        "POST",
        "/v1/prime",
        Some("scout"),
        &json!({"event": {"text": "the gate"}}),
    );
    assert_eq!(status, 200, "{answer}");
    let cued = &answer["cued"];
    assert_eq!(cued["items"][0]["id"], id);
    assert!(
        cued["text"]
            .as_str()
            .unwrap()
            .contains("The gate sticks &amp; needs oil.")
    );
    assert_eq!(answer["standing"]["text"], "");
    assert_eq!(answer["standing"]["unchanged"], false);
    assert_eq!(answer["policy_version"], "notes.v1");
    assert_eq!(answer["token_estimate"], "characters / 4, rounded up");
    assert!(Uuid::parse_str(answer["decision_id"].as_str().unwrap()).is_ok());
    assert_eq!(answer["context_hash"].as_str().unwrap().len(), 64);
    assert_eq!(
        answer["left_out"],
        json!({"standing": 0, "cued": 0, "recent": 0})
    );

    // A budget too small for the item leaves it out, and says so.
    let (_, small) = notes.call(
        "POST",
        "/v1/prime",
        Some("scout"),
        &json!({"event": {"text": "the gate"}, "budget": {"cued": 1}}),
    );
    assert_eq!(small["cued"]["items"], json!([]));
    assert_eq!(small["left_out"]["cued"], 1);

    // Another agent's priming does not see it.
    let (_, other) = notes.call(
        "POST",
        "/v1/prime",
        Some("other"),
        &json!({"event": {"text": "x"}}),
    );
    assert_eq!(other["cued"]["items"], json!([]));
}

#[test]
fn the_package_checks_the_agent_the_person_and_the_body_before_the_server() {
    let notes = Running::start(Notes::default());
    let prime = json!({"event": {"text": "hello"}});
    for agent in [None, Some("Not An Agent")] {
        let (status, answer) = notes.call("POST", "/v1/prime", agent, &prime);
        assert_eq!(
            (status, &answer["error"]["code"]),
            (400, &json!("bad_request"))
        );
    }
    let (status, _) = notes.call("POST", "/v1/prime", Some("person"), &prime);
    assert_eq!(status, 403);
    let (status, _) = notes.call(
        "POST",
        "/v1/memories",
        Some("person"),
        &json!({"content": "x", "kind": "fact"}),
    );
    assert_eq!(status, 403);
    let (status, answer) = notes.call(
        "POST",
        "/v1/memories",
        Some("scout"),
        &json!({"content": "x", "kind": "rumor"}),
    );
    assert_eq!(status, 400);
    assert_eq!(
        answer["error"]["message"],
        "`kind` must be episode, fact, intent or trait."
    );
    let (_, answer) = notes.call("POST", "/v1/prime", Some("scout"), &prime);
    assert_eq!(
        answer["cued"]["items"],
        json!([]),
        "nothing refused was stored"
    );
}

#[test]
fn an_offered_call_reaches_the_server_with_the_mind_it_may_act_on() {
    let lister = Running::start(Lister);
    let (_, capabilities) = lister.call("GET", "/v1/capabilities", None, &Value::Null);
    assert_eq!(capabilities["calls"], json!(["prime", "remember", "list"]));

    let (status, page) = lister.call("GET", "/v1/memories", Some("scout"), &Value::Null);
    assert_eq!((status, &page["next"]), (200, &json!("scout:50")));
    let (_, page) = lister.call(
        "GET",
        "/v1/memories?mind=person&limit=7",
        Some("scout"),
        &Value::Null,
    );
    assert_eq!(page["next"], "person:7");
    let (status, _) = lister.call(
        "GET",
        "/v1/memories?mind=other",
        Some("scout"),
        &Value::Null,
    );
    assert_eq!(status, 403);
    let (status, _) = lister.call("GET", "/v1/memories?limit=0", Some("scout"), &Value::Null);
    assert_eq!(status, 400);
    let (status, _) = lister.call("GET", "/v1/export", Some("scout"), &Value::Null);
    assert_eq!(status, 501);
}

#[test]
fn the_socket_is_the_owners_alone_and_a_second_server_is_refused() {
    let notes = Running::start(Notes::default());
    let mode = std::fs::metadata(&notes.socket)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let _guard = notes.runtime.enter();
    let second = Socket::bind(&notes.socket);
    assert!(matches!(second, Err(BindError::AlreadyRunning { .. })));
}

#[test]
fn shutdown_closes_keep_alive_clients_before_releasing_the_socket() {
    use std::io::BufRead as _;
    use std::time::Duration;

    let mut server = Running::start(Notes::default());
    let mut stream = UnixStream::connect(&server.socket).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .write_all(b"GET /v1/capabilities HTTP/1.1\r\nhost: localhost\r\n\r\n")
        .unwrap();
    let mut reader = std::io::BufReader::new(stream);
    let mut status = String::new();
    reader.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"));
    server.stop();
    let mut rest = Vec::new();
    reader
        .read_to_end(&mut rest)
        .expect("old connection must reach EOF while runtime is live");
    let _guard = server.runtime.enter();
    let _rebound = Socket::bind(&server.socket).unwrap();
}
