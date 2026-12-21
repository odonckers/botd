//! The adapter against a scripted HTTP server that speaks chat completions
//! (and, for one test, botd's MCP tool endpoint), driven through the
//! harness traits only.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_harness::domain::{
    HarnessContent, ItemResult, ModelId, ModelSelection, PermissionMode, ProfileId, RequestAnswer,
    RequestDetails, RequestId, ThreadId, ToolKind, Tools, TurnId, TurnOutcome, UserMessage,
};
use botd_harness::{
    EnsureThread, Environment, ForkThread, HarnessDriver, HarnessError, HarnessEvent, OpenSession,
    Probe, ProcessLedger, RollbackTarget, ServerInstanceId, Session, ToolEndpoint, TurnInput,
};
use botd_harness_botd::{Api, Settings};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const WAIT: Duration = Duration::from_secs(20);
const THREAD: ThreadId = ThreadId::from_u128(0x77);

// The scripted server.

#[derive(Clone, Debug)]
struct Req {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Value,
}

impl Req {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

enum Reply {
    Sse(String),
    Json(Value),
    Status(u16, String),
    /// Headers and the start of a stream, then silence until the client leaves.
    Hang(String),
}

struct Fake {
    addr: std::net::SocketAddr,
    seen: Arc<Mutex<Vec<Req>>>,
}

impl Fake {
    async fn start(handler: impl Fn(&Req) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let (handler, log) = (Arc::clone(&handler), Arc::clone(&log));
                tokio::spawn(async move {
                    let Some(req) = read_request(&mut socket).await else {
                        return;
                    };
                    log.lock().unwrap().push(req.clone());
                    let (status, kind, body, hang) = match handler(&req) {
                        Reply::Sse(b) => (200, "text/event-stream", b, false),
                        Reply::Json(v) => (200, "application/json", v.to_string(), false),
                        Reply::Status(code, b) => (code, "application/json", b, false),
                        Reply::Hang(b) => (200, "text/event-stream", b, true),
                    };
                    let head = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\nconnection: close\r\n\r\n"
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(body.as_bytes()).await;
                    let _ = socket.flush().await;
                    if hang {
                        let mut sink = [0u8; 64];
                        while matches!(socket.read(&mut sink).await, Ok(n) if n > 0) {}
                    }
                });
            }
        });
        Self { addr, seen }
    }

    fn url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    /// The chat completions requests so far.
    fn chats(&self) -> Vec<Req> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path.ends_with("/chat/completions"))
            .cloned()
            .collect()
    }

    fn all(&self) -> Vec<Req> {
        self.seen.lock().unwrap().clone()
    }
}

async fn read_request(socket: &mut tokio::net::TcpStream) -> Option<Req> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next()?.split_whitespace();
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < length {
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Req {
        method,
        path,
        headers,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}

fn sse(chunks: &[Value]) -> Reply {
    let mut body = String::new();
    for chunk in chunks {
        let _ = write!(body, "data: {chunk}\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    Reply::Sse(body)
}

fn say(text: &str) -> Reply {
    sse(&[
        json!({"choices": [{"index": 0, "delta": {"content": text}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 10, "completion_tokens": 3}}),
    ])
}

fn call(id: &str, name: &str, arguments: &Value) -> Reply {
    sse(&[
        json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": name, "arguments": arguments.to_string()}}]}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 20, "completion_tokens": 5}}),
    ])
}

/// Replies by the number of the chat request: the `n`th gets `script[n]`,
/// and any later one `say("done")`.
fn scripted(script: Vec<Reply>) -> impl Fn(&Req) -> Reply + Send + Sync + 'static {
    let script = Mutex::new(script.into_iter().map(Some).collect::<Vec<_>>());
    let n = AtomicUsize::new(0);
    move |req| {
        if !req.path.ends_with("/chat/completions") {
            return Reply::Status(404, "{}".to_owned());
        }
        let i = n.fetch_add(1, Ordering::SeqCst);
        script
            .lock()
            .unwrap()
            .get_mut(i)
            .and_then(Option::take)
            .unwrap_or_else(|| say("done"))
    }
}

// The rig.

struct Rig {
    dir: TempDir,
    cwd: PathBuf,
    driver: Arc<dyn HarnessDriver>,
}

fn rig_with(api: Api, base_url: String, key: Option<&str>, search: Option<PathBuf>) -> Rig {
    rig_from(api, base_url, key, search, None)
}

fn rig_from(
    api: Api,
    base_url: String,
    key: Option<&str>,
    search: Option<PathBuf>,
    default_model: Option<&str>,
) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let ledger =
        ProcessLedger::open(&dir.path().join("ledger"), ServerInstanceId::random()).unwrap();
    let driver = botd_harness_botd::driver(
        ProfileId("api".to_owned()),
        Settings {
            api,
            base_url,
            key: key.map(str::to_owned),
            env: Environment {
                inherited: vec![("PATH".into(), "/usr/bin:/bin".into())],
                configured: vec![],
            },
            search,
            fetch_allow: vec![],
            protected_files: vec![],
            secrets: vec![],
            data_dir: dir.path().join("data"),
            default_model: default_model.map(str::to_owned),
        },
        ledger,
    )
    .unwrap();
    Rig { dir, cwd, driver }
}

fn rig(fake: &Fake) -> Rig {
    rig_with(Api::Mistral, fake.url(), Some("sk-test-key"), None)
}

impl Rig {
    async fn open(&self) -> Session {
        self.open_with(None).await
    }

    async fn open_with(&self, tools: Option<ToolEndpoint>) -> Session {
        self.driver
            .open_session(OpenSession {
                cwd: self.cwd.clone(),
                thread: THREAD,
                trusted: false,
                tools,
                skills: Vec::new(),
            })
            .await
            .expect("opens")
    }

    fn conversations(&self) -> PathBuf {
        self.dir.path().join("data/conversations/api")
    }
}

fn model() -> ModelSelection {
    ModelSelection {
        model: ModelId("small".to_owned()),
        options: BTreeMap::new(),
    }
}

async fn ensure(
    session: &Session,
    thread: ThreadId,
    mode: PermissionMode,
    tools: Tools,
    resume: Option<&str>,
) -> String {
    session
        .runtime
        .ensure_thread(EnsureThread {
            thread,
            model: model(),
            permission_mode: mode,
            tools,
            resume: resume.map(|r| botd_harness::domain::NativeThreadRef(r.to_owned())),
        })
        .await
        .expect("ensures")
        .0
}

async fn turn(session: &Session, thread: ThreadId, n: u128, mode: PermissionMode, text: &str) {
    session
        .runtime
        .start_turn(TurnInput {
            thread,
            turn: TurnId::from_u128(n),
            message: UserMessage {
                text: text.to_owned(),
                attachments: vec![],
            },
            model: model(),
            permission_mode: mode,
        })
        .await
        .expect("starts");
}

async fn until_end(events: &mut mpsc::Receiver<HarnessEvent>) -> Vec<HarnessEvent> {
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            let ended = matches!(event, HarnessEvent::TurnEnded { .. });
            seen.push(event);
            if ended {
                return;
            }
        }
        panic!("the channel ended before the turn did: {seen:#?}");
    })
    .await
    .unwrap_or_else(|_| panic!("no end of turn: {seen:#?}"));
    seen
}

async fn until_request(
    events: &mut mpsc::Receiver<HarnessEvent>,
) -> (Vec<HarnessEvent>, RequestId, RequestDetails) {
    let mut seen = Vec::new();
    let found = tokio::time::timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            if let HarnessEvent::RequestOpened {
                request, details, ..
            } = &event
            {
                let found = (*request, details.clone());
                seen.push(event);
                return Some(found);
            }
            seen.push(event);
        }
        None
    })
    .await
    .expect("a request in time")
    .expect("a request");
    (seen, found.0, found.1)
}

fn observation(events: &[HarnessEvent]) -> &botd_harness::TurnObservation {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            HarnessEvent::CapabilitiesObserved { observation, .. } => Some(observation),
            _ => None,
        })
        .expect("observed capabilities")
}

fn outcome(events: &[HarnessEvent]) -> TurnOutcome {
    events
        .iter()
        .find_map(|e| match e {
            HarnessEvent::TurnEnded { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .expect("a turn end")
}

fn replies(events: &[HarnessEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Item {
                content: HarnessContent::AssistantMessage { text },
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn tool_names(req: &Req) -> Vec<String> {
    req.body["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn roles(req: &Req) -> Vec<String> {
    req.body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap().to_owned())
        .collect()
}

fn history_text(req: &Req) -> String {
    req.body["messages"].to_string()
}

/// Writes a program `sh` can run. `sh` writes it, not this process: a file
/// this process has open for writing is open as well in every child another
/// test thread forks meanwhile, and running it then fails with "Text file
/// busy".
fn write_program(path: &std::path::Path, text: &str) {
    use std::io::Write as _;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = sh.stdin.take().unwrap();
    stdin.write_all(text.as_bytes()).unwrap();
    drop(stdin);
    assert!(sh.wait().unwrap().success(), "sh wrote {}", path.display());
}

// The tests.

#[tokio::test]
async fn a_turn_that_answers_text_streams_it_records_usage_and_settles() {
    check_streamed_usage(Api::Mistral, Some("sk-test-key")).await;
}

#[tokio::test]
async fn keyless_openai_streams_and_reports_usage() {
    check_streamed_usage(Api::Openai, None).await;
}

async fn check_streamed_usage(api: Api, key: Option<&str>) {
    let fake = Fake::start(scripted(vec![say("Hello there")])).await;
    let rig = rig_with(api, fake.url(), key, None);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::FullAccess,
        Tools::all(),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "hi").await;
    let events = until_end(&mut session.events).await;

    assert_eq!(outcome(&events), TurnOutcome::Completed);
    assert_eq!(replies(&events), ["Hello there"]);
    assert_eq!(
        observation(&events).provider,
        Ok([
            botd_harness::domain::ProviderFeature::Streaming,
            botd_harness::domain::ProviderFeature::Usage
        ]
        .into_iter()
        .collect())
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, HarnessEvent::Delta(d) if d.text == "Hello there"))
    );
    let usage = events
        .iter()
        .find_map(|e| match e {
            HarnessEvent::Usage { usage, .. } => Some(*usage),
            _ => None,
        })
        .expect("usage");
    assert_eq!((usage.input_tokens, usage.output_tokens), (10, 3));
    assert!(matches!(events.first(), Some(HarnessEvent::Status(_))));

    let chats = fake.chats();
    assert_eq!(chats.len(), 1);
    assert_eq!(
        chats[0].header("authorization"),
        key.map(|k| format!("Bearer {k}")).as_deref()
    );
    assert_eq!(chats[0].body["model"], "small");
    assert_eq!(chats[0].body["stream"], true);
    assert_eq!(roles(&chats[0]), ["system", "user"]);
}

/// Opens `THREAD` and runs one turn, both asking for the model `default`,
/// as a thread that names no model does.
async fn a_turn_on_the_default_model(rig: &Rig) -> Vec<HarnessEvent> {
    let default = || ModelSelection {
        model: ModelId(botd_harness_botd::DEFAULT_MODEL.to_owned()),
        options: BTreeMap::new(),
    };
    let mut session = rig.open().await;
    session
        .runtime
        .ensure_thread(EnsureThread {
            thread: THREAD,
            model: default(),
            permission_mode: PermissionMode::FullAccess,
            tools: Tools::all(),
            resume: None,
        })
        .await
        .expect("ensures");
    session
        .runtime
        .start_turn(TurnInput {
            thread: THREAD,
            turn: TurnId::from_u128(1),
            message: UserMessage {
                text: "hi".to_owned(),
                attachments: vec![],
            },
            model: default(),
            permission_mode: PermissionMode::FullAccess,
        })
        .await
        .expect("starts");
    until_end(&mut session.events).await
}

#[tokio::test]
async fn a_thread_that_names_no_model_runs_on_the_provider_s_model() {
    let fake = Fake::start(scripted(vec![say("Hello")])).await;
    let rig = rig_from(
        Api::Mistral,
        fake.url(),
        Some("k"),
        None,
        Some("small-latest"),
    );
    let events = a_turn_on_the_default_model(&rig).await;

    assert_eq!(outcome(&events), TurnOutcome::Completed);
    assert_eq!(fake.chats()[0].body["model"], "small-latest");
}

#[tokio::test]
async fn a_thread_that_names_no_model_fails_when_the_provider_names_none() {
    let fake = Fake::start(scripted(vec![say("Hello")])).await;
    let rig = rig(&fake);
    let events = a_turn_on_the_default_model(&rig).await;

    let TurnOutcome::Failed { message } = outcome(&events) else {
        panic!("the turn should fail");
    };
    assert!(
        message.contains("set `model` in the profile's provider"),
        "{message}"
    );
    assert!(fake.chats().is_empty(), "nothing is sent to the provider");
}

#[tokio::test]
async fn a_turn_that_calls_read_gets_the_file_and_then_answers() {
    check_read_tool(Api::Mistral, Some("sk-test-key")).await;
}

#[tokio::test]
async fn keyless_openai_completes_a_read_tool_call() {
    check_read_tool(Api::Openai, None).await;
}

async fn check_read_tool(api: Api, key: Option<&str>) {
    let fake = Fake::start(scripted(vec![
        call("call00001", "read", &json!({"path": "notes.txt"})),
        say("It says: alpha"),
    ]))
    .await;
    let rig = rig_with(api, fake.url(), key, None);
    std::fs::write(rig.cwd.join("notes.txt"), "alpha\nbeta\n").unwrap();
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::ApprovalRequired,
        Tools::all(),
        None,
    )
    .await;
    turn(
        &session,
        THREAD,
        1,
        PermissionMode::ApprovalRequired,
        "read notes",
    )
    .await;
    let events = until_end(&mut session.events).await;

    assert_eq!(outcome(&events), TurnOutcome::Completed);
    assert_eq!(replies(&events), ["It says: alpha"]);
    assert_eq!(
        observation(&events).enforcement,
        Ok(
            [(ToolKind::Read, botd_harness::domain::ToolDecision::Allowed)]
                .into_iter()
                .collect()
        )
    );
    // Reading asks nothing in any mode.
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, HarnessEvent::RequestOpened { .. }))
    );
    let closed = events
        .iter()
        .find_map(|e| match e {
            HarnessEvent::ItemClosed { outcome, .. } => Some(outcome.clone()),
            _ => None,
        })
        .expect("the tool item closes");
    let Some(ItemResult::Tool { output, is_error }) = closed.result else {
        panic!("a tool result");
    };
    assert!(!is_error && output.as_str().unwrap().contains("alpha"));

    let second = &fake.chats()[1];
    assert_eq!(roles(second), ["system", "user", "assistant", "tool"]);
    let tool_message = &second.body["messages"][3];
    assert_eq!(tool_message["tool_call_id"], "call00001");
    assert!(tool_message["content"].as_str().unwrap().contains("beta"));
    assert_eq!(
        second.body["messages"][2]["tool_calls"][0]["function"]["name"],
        "read"
    );
}

#[tokio::test]
async fn read_pages_join_at_the_line_cap_and_search_skips_ignored_files() {
    let fake = Fake::start(scripted(vec![
        call("call00001", "read", &json!({"path":"notes.txt"})),
        call(
            "call00002",
            "read",
            &json!({"path":"notes.txt","offset":2001}),
        ),
        call("call00003", "grep", &json!({"pattern":"boundary"})),
        call("call00004", "find", &json!({"pattern":"*.txt"})),
        say("done"),
    ]))
    .await;
    let rig = rig(&fake);
    std::fs::create_dir(rig.cwd.join(".git")).unwrap();
    std::fs::write(rig.cwd.join(".gitignore"), "ignored/\n").unwrap();
    std::fs::create_dir(rig.cwd.join("ignored")).unwrap();
    std::fs::write(rig.cwd.join("ignored/other.txt"), "boundary\n").unwrap();
    let mut lines: Vec<_> = (1..=2002).map(|n| format!("row {n}")).collect();
    lines[1999].push_str(" boundary");
    lines[2000].push_str(" boundary");
    std::fs::write(rig.cwd.join("notes.txt"), lines.join("\n")).unwrap();

    let mut session = rig.open().await;
    let mode = PermissionMode::ApprovalRequired;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "read and search").await;
    assert_eq!(
        outcome(&until_end(&mut session.events).await),
        TurnOutcome::Completed
    );

    let chats = fake.chats();
    let messages = chats.last().unwrap().body["messages"].as_array().unwrap();
    let results: Vec<_> = messages
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(results.len(), 4);
    assert!(results[0].contains("offset=2001"));
    let rows: Vec<_> = results[..2]
        .iter()
        .flat_map(|page| page.lines())
        .filter(|line| line.starts_with("row "))
        .collect();
    assert_eq!(rows, lines);
    assert_eq!(
        results[2].lines().collect::<Vec<_>>(),
        [
            "notes.txt:2000: row 2000 boundary",
            "notes.txt:2001: row 2001 boundary",
        ]
    );
    assert_eq!(results[3].trim(), "notes.txt");
}

#[tokio::test]
async fn the_thread_s_tool_kinds_decide_which_tools_the_model_is_offered() {
    let script = || scripted(vec![say("a"), say("b"), say("c"), say("d")]);
    let fake = Fake::start(script()).await;
    let rig = rig(&fake);
    let cases: Vec<(Vec<ToolKind>, Vec<&str>)> = vec![
        (vec![ToolKind::Read], vec!["read", "grep", "find", "ls"]),
        (vec![ToolKind::Edit], vec!["edit", "write"]),
        (vec![ToolKind::Shell], vec!["bash"]),
        // No search script is configured, so web is fetch alone.
        (vec![ToolKind::Web], vec!["fetch"]),
    ];
    for (n, (kinds, _)) in cases.iter().enumerate() {
        let thread = ThreadId::from_u128(100 + n as u128);
        let mut session = rig.open().await;
        ensure(
            &session,
            thread,
            PermissionMode::FullAccess,
            kinds.iter().copied().collect(),
            None,
        )
        .await;
        turn(&session, thread, 1, PermissionMode::FullAccess, "go").await;
        let events = until_end(&mut session.events).await;
        assert_eq!(
            observation(&events).offered,
            Ok(kinds.iter().copied().collect())
        );
    }
    for ((_, expected), req) in cases.iter().zip(fake.chats()) {
        assert_eq!(tool_names(&req), *expected);
    }

    // With no kind at all the model gets no tools.
    let fake = Fake::start(script()).await;
    let rig = self::rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::FullAccess,
        Tools::from_iter([]),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "go").await;
    until_end(&mut session.events).await;
    assert!(fake.chats()[0].body.get("tools").is_none());
}

#[tokio::test]
async fn a_search_script_adds_search_to_the_web_tools_and_runs_with_the_query() {
    let fake = Fake::start(scripted(vec![
        call("call00001", "search", &json!({"query": "rust async"})),
        say("found"),
    ]))
    .await;
    let scripts = tempfile::tempdir().unwrap();
    let script = scripts.path().join("search.sh");
    write_program(
        &script,
        "#!/bin/sh
echo \"results for: $1\"
",
    );
    let rig = rig_with(Api::Mistral, fake.url(), Some("k"), Some(script));
    let mut session = rig.open().await;
    let web: Tools = [ToolKind::Web].into_iter().collect();
    ensure(
        &session,
        THREAD,
        PermissionMode::ApprovalRequired,
        web,
        None,
    )
    .await;
    turn(
        &session,
        THREAD,
        1,
        PermissionMode::ApprovalRequired,
        "search",
    )
    .await;
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Completed);
    assert_eq!(tool_names(&fake.chats()[0]), ["fetch", "search"]);
    assert!(history_text(&fake.chats()[1]).contains("results for: rust async"));
}

#[tokio::test]
async fn a_tool_outside_the_kinds_is_not_run_even_if_the_model_asks_for_it() {
    let fake = Fake::start(scripted(vec![
        call("call00001", "bash", &json!({"command": "touch escaped"})),
        say("ok"),
    ]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    let read: Tools = [ToolKind::Read].into_iter().collect();
    ensure(&session, THREAD, PermissionMode::FullAccess, read, None).await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "go").await;
    let events = until_end(&mut session.events).await;
    let observed = observation(&events);
    assert!(
        observed
            .enforcement
            .as_ref()
            .unwrap()
            .contains(&(ToolKind::Shell, botd_harness::domain::ToolDecision::Refused))
    );
    assert!(
        observed
            .provider
            .as_ref()
            .unwrap()
            .contains(&botd_harness::domain::ProviderFeature::ToolCall)
    );
    assert_eq!(outcome(&events), TurnOutcome::Completed);
    assert!(!rig.cwd.join("escaped").exists());
    assert!(history_text(&fake.chats()[1]).contains("no tool called"));
}

#[tokio::test]
async fn a_command_in_approval_required_waits_for_the_user_and_a_denial_keeps_it_from_running() {
    let fake = Fake::start(scripted(vec![
        call("call00001", "bash", &json!({"command": "touch ran"})),
        say("I was denied"),
    ]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::ApprovalRequired,
        Tools::all(),
        None,
    )
    .await;
    turn(
        &session,
        THREAD,
        1,
        PermissionMode::ApprovalRequired,
        "make a file",
    )
    .await;
    let (seen, request, details) = until_request(&mut session.events).await;
    assert!(
        observation(&seen)
            .enforcement
            .as_ref()
            .unwrap()
            .contains(&(ToolKind::Shell, botd_harness::domain::ToolDecision::Asked))
    );
    let RequestDetails::Approval {
        summary, options, ..
    } = details
    else {
        panic!("an approval");
    };
    assert_eq!(summary, "touch ran");
    assert_eq!(
        options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["allow", "deny"]
    );
    // Nothing runs while the request waits.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!rig.cwd.join("ran").exists());
    session
        .runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "deny".to_owned(),
            },
        )
        .await
        .unwrap();
    let events = until_end(&mut session.events).await;
    let observed = observation(&events);
    assert!(
        observed
            .enforcement
            .as_ref()
            .unwrap()
            .contains(&(ToolKind::Shell, botd_harness::domain::ToolDecision::Refused))
    );
    assert!(
        observed
            .provider
            .as_ref()
            .unwrap()
            .contains(&botd_harness::domain::ProviderFeature::ToolCall)
    );
    assert_eq!(outcome(&events), TurnOutcome::Completed);
    assert!(!rig.cwd.join("ran").exists());
    assert!(history_text(&fake.chats()[1]).contains("denied"));
}

#[tokio::test]
async fn an_allowed_command_runs_in_the_threads_folder_without_the_api_key() {
    let fake = Fake::start(scripted(vec![
        call(
            "call00001",
            "bash",
            &json!({"command": "pwd; echo \"key=[$MISTRAL_API_KEY]\"; echo oops >&2; exit 3"}),
        ),
        say("done"),
    ]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::ApprovalRequired,
        Tools::all(),
        None,
    )
    .await;
    turn(
        &session,
        THREAD,
        1,
        PermissionMode::ApprovalRequired,
        "run it",
    )
    .await;
    let (_, request, _) = until_request(&mut session.events).await;
    session
        .runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "allow".to_owned(),
            },
        )
        .await
        .unwrap();
    let events = until_end(&mut session.events).await;
    let observed = observation(&events);
    assert!(
        observed
            .enforcement
            .as_ref()
            .unwrap()
            .contains(&(ToolKind::Shell, botd_harness::domain::ToolDecision::Allowed))
    );
    assert!(
        observed
            .provider
            .as_ref()
            .unwrap()
            .contains(&botd_harness::domain::ProviderFeature::ToolCall)
    );
    let result = events
        .iter()
        .find_map(|e| match e {
            HarnessEvent::ItemClosed { outcome, .. } => outcome.result.clone(),
            _ => None,
        })
        .expect("a command result");
    let ItemResult::Command { output, exit_code } = result else {
        panic!("a command result");
    };
    assert_eq!(exit_code, Some(3));
    let canonical = rig.cwd.canonicalize().unwrap();
    assert!(output.contains(canonical.to_str().unwrap()), "{output}");
    assert!(
        output.contains("key=[]"),
        "the key reached a command: {output}"
    );
    assert!(output.contains("oops"), "{output}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, HarnessEvent::Delta(d) if d.text.contains("oops")))
    );
}

#[tokio::test]
async fn modes_ask_exactly_where_the_spec_says() {
    use botd_harness_botd::asks_before;
    assert!(asks_before(PermissionMode::ApprovalRequired, "edit"));
    assert!(asks_before(PermissionMode::ApprovalRequired, "write"));
    assert!(asks_before(PermissionMode::ApprovalRequired, "bash"));
    assert!(!asks_before(PermissionMode::ApprovalRequired, "read"));
    assert!(!asks_before(PermissionMode::AutoAcceptEdits, "edit"));
    assert!(asks_before(PermissionMode::AutoAcceptEdits, "bash"));
    assert!(!asks_before(PermissionMode::FullAccess, "bash"));
    assert!(!asks_before(PermissionMode::FullAccess, "write"));
    assert!(asks_before(PermissionMode::ApprovalRequired, "fetch"));
    assert!(!asks_before(PermissionMode::AutoAcceptEdits, "fetch"));
    assert!(!asks_before(PermissionMode::FullAccess, "fetch"));
    assert!(!asks_before(PermissionMode::ApprovalRequired, "search"));

    // And through the loop: auto-accepted edits run with no request.
    let fake = Fake::start(scripted(vec![
        call(
            "call00001",
            "write",
            &json!({"path": "out.txt", "content": "x"}),
        ),
        say("written"),
    ]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::AutoAcceptEdits,
        Tools::all(),
        None,
    )
    .await;
    turn(
        &session,
        THREAD,
        1,
        PermissionMode::AutoAcceptEdits,
        "write",
    )
    .await;
    let events = until_end(&mut session.events).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, HarnessEvent::RequestOpened { .. }))
    );
    assert_eq!(
        std::fs::read_to_string(rig.cwd.join("out.txt")).unwrap(),
        "x"
    );
}

fn alive(pid: i32) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps reads the helper's process state");
    if !output.status.success() {
        assert!(
            output.status.code() == Some(1) && output.stdout.is_empty() && output.stderr.is_empty(),
            "ps failed: {output:?}"
        );
        return false;
    }
    let state = std::str::from_utf8(&output.stdout).unwrap().trim();
    assert!(!state.is_empty(), "ps returned no process state");
    !state.starts_with('Z')
}

#[tokio::test]
async fn an_interrupt_kills_a_running_commands_process_group_and_ends_the_turn() {
    let fake = Fake::start(scripted(vec![call(
        "call00001",
        "bash",
        &json!({"command": "sleep 300 & echo $! > helper.pid; wait"}),
    )]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::FullAccess,
        Tools::all(),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "wait").await;
    let pidfile = rig.cwd.join("helper.pid");
    let pid: i32 = tokio::time::timeout(WAIT, async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&pidfile)
                && let Ok(pid) = text.trim().parse()
            {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the command started");
    assert!(alive(pid));
    session
        .runtime
        .interrupt(THREAD, TurnId::from_u128(1), Duration::from_secs(10))
        .await
        .expect("the interrupt is confirmed");
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Interrupted);
    assert!(!alive(pid), "the helper outlived the interrupt");
    // The command's item ends interrupted.
    assert!(events.iter().any(|e| matches!(
        e,
        HarnessEvent::ItemClosed { outcome, .. }
            if outcome.status == botd_harness::domain::ClosedStatus::Interrupted
    )));
    // The thread takes another turn.
    turn(&session, THREAD, 2, PermissionMode::FullAccess, "again").await;
    assert_eq!(
        outcome(&until_end(&mut session.events).await),
        TurnOutcome::Completed
    );
}

#[tokio::test]
async fn an_interrupt_stops_a_model_call_that_is_still_streaming() {
    check_stream_interrupt(Api::Mistral, Some("sk-test-key")).await;
}

#[tokio::test]
async fn keyless_openai_can_be_interrupted_mid_stream() {
    check_stream_interrupt(Api::Openai, None).await;
}

async fn check_stream_interrupt(api: Api, key: Option<&str>) {
    let fake = Fake::start(|req| {
        if req.path.ends_with("/chat/completions") {
            Reply::Hang("data: {\"choices\":[{\"delta\":{\"content\":\"par\"}}]}\n\n".to_owned())
        } else {
            Reply::Status(404, "{}".to_owned())
        }
    })
    .await;
    let rig = rig_with(api, fake.url(), key, None);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::FullAccess,
        Tools::all(),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "slow").await;
    tokio::time::timeout(WAIT, async {
        while let Some(event) = session.events.recv().await {
            if matches!(event, HarnessEvent::Delta(_)) {
                return;
            }
        }
    })
    .await
    .expect("the first piece arrives");
    session
        .runtime
        .interrupt(THREAD, TurnId::from_u128(1), Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(
        outcome(&until_end(&mut session.events).await),
        TurnOutcome::Interrupted
    );
}

#[tokio::test]
async fn closing_a_session_with_a_turn_open_reports_it_ended_and_closes_the_channel() {
    let fake = Fake::start(|_| Reply::Hang(String::new())).await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::FullAccess,
        Tools::all(),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "slow").await;
    session.runtime.close().await;
    let mut ended = false;
    while let Some(event) = tokio::time::timeout(WAIT, session.events.recv())
        .await
        .unwrap()
    {
        ended |= matches!(event, HarnessEvent::TurnEnded { .. });
    }
    assert!(ended, "the open turn was not reported ended");
    assert!(matches!(
        session
            .runtime
            .start_turn(TurnInput {
                thread: THREAD,
                turn: TurnId::from_u128(2),
                message: UserMessage {
                    text: "x".into(),
                    attachments: vec![]
                },
                model: model(),
                permission_mode: PermissionMode::FullAccess,
            })
            .await,
        Err(HarnessError::SessionStopped)
    ));
}

#[tokio::test]
async fn a_server_that_refuses_fails_the_turn_with_its_own_words() {
    let fake =
        Fake::start(|_| Reply::Status(401, json!({"message": "Unauthorized"}).to_string())).await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::FullAccess,
        Tools::all(),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "hi").await;
    let TurnOutcome::Failed { message } = outcome(&until_end(&mut session.events).await) else {
        panic!("a failed turn");
    };
    assert!(
        message.contains("401") && message.contains("Unauthorized"),
        "{message}"
    );
    assert!(!message.contains("sk-test-key"));
}

#[tokio::test]
async fn resume_rollback_and_fork_work_on_the_conversation_file() {
    let fake = Fake::start(scripted(vec![
        say("r1"),
        say("r2"),
        say("r3"),
        say("r4"),
        say("r5"),
    ]))
    .await;
    let rig = rig(&fake);
    let mode = PermissionMode::FullAccess;

    let mut session = rig.open().await;
    let native = ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "first question").await;
    until_end(&mut session.events).await;
    turn(&session, THREAD, 2, mode, "second question").await;
    until_end(&mut session.events).await;
    // The conversation is a plain file in botd's data folder.
    let file = rig.conversations().join(format!("{native}.jsonl"));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("first question") && text.contains("r2"));
    session.runtime.close().await;

    // A new session resumes it: the model sees both turns.
    let mut session = rig.open().await;
    assert_eq!(
        ensure(&session, THREAD, mode, Tools::all(), Some(&native)).await,
        native
    );
    turn(&session, THREAD, 3, mode, "third question").await;
    until_end(&mut session.events).await;
    let seen = history_text(&fake.chats()[2]);
    assert!(
        seen.contains("first question") && seen.contains("r2") && seen.contains("third question")
    );

    // Rolling back to the end of turn 1 drops turns 2 and 3 from the next request.
    session
        .runtime
        .rollback(THREAD, RollbackTarget::Turn(TurnId::from_u128(1)))
        .await
        .unwrap();
    turn(&session, THREAD, 4, mode, "fourth question").await;
    until_end(&mut session.events).await;
    let seen = history_text(&fake.chats()[3]);
    assert!(seen.contains("first question") && seen.contains("r1"));
    assert!(!seen.contains("second question") && !seen.contains("third question"));
    // A turn that is not in the conversation cannot be rolled back to.
    assert!(
        session
            .runtime
            .rollback(THREAD, RollbackTarget::Turn(TurnId::from_u128(99)))
            .await
            .is_err()
    );

    // A fork up to turn 1 is a conversation of its own for another thread.
    let other = ThreadId::from_u128(0x78);
    let forked = session
        .runtime
        .fork(ForkThread {
            source: THREAD,
            up_to: Some(TurnId::from_u128(1)),
            target: other,
        })
        .await
        .unwrap()
        .0;
    assert_ne!(forked, native);
    assert!(rig.conversations().join(format!("{forked}.jsonl")).exists());
    assert_eq!(
        ensure(&session, other, mode, Tools::all(), Some(&forked)).await,
        forked
    );
    turn(&session, other, 1, mode, "fork question").await;
    until_end(&mut session.events).await;
    let seen = history_text(&fake.chats()[4]);
    assert!(seen.contains("first question") && seen.contains("fork question"));
    assert!(!seen.contains("fourth question"));

    // Rolling back to the start empties the conversation.
    session
        .runtime
        .rollback(THREAD, RollbackTarget::ThreadStart)
        .await
        .unwrap();
    turn(&session, THREAD, 5, mode, "fresh").await;
    until_end(&mut session.events).await;
    assert_eq!(roles(&fake.chats()[5]), ["system", "user"]);
}

#[tokio::test]
async fn compact_asks_the_model_for_a_summary_and_the_next_request_starts_from_it() {
    let fake = Fake::start(|req| {
        if !req.path.ends_with("/chat/completions") {
            return Reply::Status(404, "{}".to_owned());
        }
        if req.body["stream"] == false {
            Reply::Json(json!({"choices": [{"message": {"role": "assistant", "content": "SUMMARY: talked about owls"}}]}))
        } else {
            say("ok")
        }
    })
    .await;
    let rig = rig(&fake);
    let mode = PermissionMode::FullAccess;
    let mut session = rig.open().await;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "tell me about owls").await;
    until_end(&mut session.events).await;
    session.runtime.compact(THREAD).await.unwrap();
    turn(&session, THREAD, 2, mode, "and now?").await;
    until_end(&mut session.events).await;

    let chats = fake.chats();
    assert_eq!(chats[1].body["stream"], false);
    assert!(history_text(&chats[1]).contains("tell me about owls"));
    assert!(chats[1].body.get("tools").is_none());
    let last = history_text(&chats[2]);
    assert!(last.contains("SUMMARY: talked about owls") && last.contains("and now?"));
    assert!(!last.contains("tell me about owls"), "{last}");
}

#[tokio::test]
async fn botds_tool_endpoint_is_offered_with_a_prefix_and_called_with_the_token() {
    let chat = AtomicUsize::new(0);
    let fake = Fake::start(move |req| {
        if req.path == "/mcp" {
            let method = req.body["method"].as_str().unwrap_or_default();
            let id = req.body["id"].clone();
            return match method {
                "initialize" => Reply::Json(json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fake", "version": "1"}}})),
                "tools/list" => Reply::Json(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [{
                    "name": "message_bot", "description": "Message a bot",
                    "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}}]}})),
                "tools/call" => Reply::Sse(format!("event: message\ndata: {}\n\n", json!({
                    "jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": "sent to bot"}]}}))),
                _ => Reply::Status(202, String::new()),
            };
        }
        match chat.fetch_add(1, Ordering::SeqCst) {
            0 => call("call00001", "botd__message_bot", &json!({"text": "hello"})),
            _ => say("the bot was told"),
        }
    })
    .await;
    let rig = rig(&fake);
    let mut session = rig
        .open_with(Some(ToolEndpoint {
            url: format!("http://{}/mcp", fake.addr),
            token: "tool-token".to_owned(),
        }))
        .await;
    // Only the endpoint's tools: the thread has no tool kinds.
    ensure(
        &session,
        THREAD,
        PermissionMode::ApprovalRequired,
        Tools::from_iter([]),
        None,
    )
    .await;
    turn(
        &session,
        THREAD,
        1,
        PermissionMode::ApprovalRequired,
        "tell the bot",
    )
    .await;
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Completed);
    // They run without asking.
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, HarnessEvent::RequestOpened { .. }))
    );
    assert_eq!(tool_names(&fake.chats()[0]), ["botd__message_bot"]);
    assert!(history_text(&fake.chats()[1]).contains("sent to bot"));
    let mcp: Vec<Req> = fake
        .all()
        .into_iter()
        .filter(|r| r.path == "/mcp")
        .collect();
    assert!(
        mcp.iter()
            .all(|r| r.header("authorization") == Some("Bearer tool-token"))
    );
    assert!(mcp.iter().any(|r| r.method == "POST"
        && r.body["method"] == "tools/call"
        && r.body["params"]["name"] == "message_bot"
        && r.body["params"]["arguments"]["text"] == "hello"));
    // The model's own key never went to the tool endpoint.
    assert!(
        mcp.iter()
            .all(|r| !format!("{:?}", r.headers).contains("sk-test-key"))
    );
}

#[tokio::test]
async fn a_message_sent_mid_turn_joins_the_conversation_before_the_next_model_call() {
    let fake = Fake::start(scripted(vec![
        call("call00001", "bash", &json!({"command": "sleep 1"})),
        say("noted"),
    ]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    ensure(
        &session,
        THREAD,
        PermissionMode::FullAccess,
        Tools::all(),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::FullAccess, "start").await;
    // Wait until the command's item opens, then steer.
    tokio::time::timeout(WAIT, async {
        while let Some(event) = session.events.recv().await {
            if matches!(
                event,
                HarnessEvent::Item {
                    content: HarnessContent::Command { .. },
                    ..
                }
            ) {
                return;
            }
        }
    })
    .await
    .unwrap();
    session
        .runtime
        .steer(botd_harness::SteerInput {
            thread: THREAD,
            turn: TurnId::from_u128(1),
            message: UserMessage {
                text: "also do this".into(),
                attachments: vec![],
            },
        })
        .await
        .unwrap();
    until_end(&mut session.events).await;
    assert!(history_text(&fake.chats()[1]).contains("also do this"));
    // Once the turn is over a message is declined.
    assert!(matches!(
        session
            .runtime
            .steer(botd_harness::SteerInput {
                thread: THREAD,
                turn: TurnId::from_u128(1),
                message: UserMessage {
                    text: "late".into(),
                    attachments: vec![]
                },
            })
            .await,
        Err(HarnessError::SteerDeclined)
    ));
}

#[tokio::test]
async fn the_models_list_keeps_tool_calling_mistral_models_and_every_openai_one() {
    let listing = json!({"data": [
        {"id": "mistral-small-latest", "capabilities": {"function_calling": true}},
        {"id": "mistral-embed", "capabilities": {"function_calling": false}},
        {"id": "codestral-latest", "capabilities": {"function_calling": true}},
        {"id": "secret-model", "capabilities": {"function_calling": true}},
    ]});
    let fake = Fake::start(move |req| {
        assert!(req.path.ends_with("/models"));
        Reply::Json(listing.clone())
    })
    .await;
    let mistral = botd_harness_botd::LoopDriver::new(
        ProfileId("m".into()),
        settings_for(Api::Mistral, &fake, Some("sk-test-key"), Path::new("/tmp")),
        ledger_in(&tempfile::tempdir().unwrap()),
    )
    .unwrap();
    let ids: Vec<String> = mistral
        .models(&["secret-model".to_owned()])
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, ["codestral-latest", "mistral-small-latest"]);
    assert_eq!(
        fake.all()[0].header("authorization"),
        Some("Bearer sk-test-key")
    );

    let local = botd_harness_botd::LoopDriver::new(
        ProfileId("l".into()),
        settings_for(Api::Openai, &fake, None, Path::new("/tmp")),
        ledger_in(&tempfile::tempdir().unwrap()),
    )
    .unwrap();
    assert_eq!(local.models(&[]).await.unwrap().len(), 4);
    // A local server needs no key, and none is sent.
    assert_eq!(fake.all()[1].header("authorization"), None);
}

fn settings_for(api: Api, fake: &Fake, key: Option<&str>, data: &Path) -> Settings {
    Settings {
        api,
        base_url: fake.url(),
        key: key.map(str::to_owned),
        env: Environment {
            inherited: vec![],
            configured: vec![],
        },
        search: None,
        fetch_allow: vec![],
        protected_files: vec![],
        secrets: vec![],
        data_dir: data.to_owned(),
        default_model: None,
    }
}

fn ledger_in(dir: &TempDir) -> Arc<ProcessLedger> {
    ProcessLedger::open(&dir.path().join("l"), ServerInstanceId::random()).unwrap()
}

#[tokio::test]
async fn mistral_needs_a_key_and_a_local_server_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let no_key = rig_with(Api::Mistral, "http://127.0.0.1:1/v1".into(), None, None);
    assert!(matches!(
        no_key.driver.probe().await,
        Probe::SignInRequired { .. }
    ));
    assert!(matches!(
        no_key
            .driver
            .open_session(OpenSession {
                cwd: dir.path().to_owned(),
                thread: THREAD,
                trusted: false,
                tools: None,
                skills: Vec::new(),
            })
            .await,
        Err(HarnessError::SignInRequired)
    ));
    let local = rig_with(Api::Openai, "http://127.0.0.1:1/v1".into(), None, None);
    assert!(matches!(local.driver.probe().await, Probe::Ready { .. }));
}

#[tokio::test]
async fn the_capabilities_name_what_the_driver_really_has() {
    use botd_harness::domain::Feature;
    let rig = rig_with(Api::Openai, "http://127.0.0.1:1/v1".into(), None, None);
    let caps = rig.driver.capabilities();
    assert!(!caps.supports(PermissionMode::Auto));
    for mode in [
        PermissionMode::ApprovalRequired,
        PermissionMode::AutoAcceptEdits,
        PermissionMode::FullAccess,
    ] {
        assert!(caps.supports(mode));
    }
    for feature in [
        Feature::Resume,
        Feature::Rollback,
        Feature::Fork,
        Feature::Compact,
        Feature::Interrupt,
        Feature::LiveModelSwitch,
        Feature::McpTools,
        Feature::CommandApproval,
    ] {
        assert!(caps.has(feature), "{feature:?}");
    }
    assert!(!caps.has(Feature::ProposedPlan) && !caps.has(Feature::Subagents));
}

#[tokio::test]
async fn the_tool_endpoint_and_its_token_never_go_through_the_instances_proxy() {
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let proxied = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&proxied);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = proxy.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            let mut sink = [0u8; 1024];
            let _ = socket.read(&mut sink).await;
        }
    });
    let chat = AtomicUsize::new(0);
    let fake = Fake::start(move |req| {
        if req.path == "/mcp" {
            let id = req.body["id"].clone();
            return match req.body["method"].as_str().unwrap_or_default() {
                "initialize" => Reply::Json(json!({"jsonrpc": "2.0", "id": id, "result": {}})),
                "tools/list" => {
                    Reply::Json(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [{
                    "name": "ping", "description": "Ping", "inputSchema": {"type": "object"}}]}}))
                }
                _ => Reply::Status(202, String::new()),
            };
        }
        match chat.fetch_add(1, Ordering::SeqCst) {
            0 => say("ok"),
            _ => say("again"),
        }
    })
    .await;
    // The model's API is reached by name, and the proxy skips that name, so
    // only the tool endpoint's address (an IP) would go to the proxy.
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let driver = botd_harness_botd::driver(
        ProfileId("api".to_owned()),
        Settings {
            api: Api::Openai,
            base_url: format!("http://localhost:{}/v1", fake.addr.port()),
            key: None,
            env: Environment {
                inherited: vec![],
                configured: vec![
                    ("HTTP_PROXY".into(), format!("http://{proxy_addr}").into()),
                    ("NO_PROXY".into(), "localhost".into()),
                ],
            },
            search: None,
            fetch_allow: vec![],
            protected_files: vec![],
            secrets: vec![],
            data_dir: dir.path().join("data"),
            default_model: None,
        },
        ledger_in(&dir),
    )
    .unwrap();
    let mut session = driver
        .open_session(OpenSession {
            cwd,
            thread: THREAD,
            trusted: false,
            tools: Some(ToolEndpoint {
                url: format!("http://{}/mcp", fake.addr),
                token: "thread-token-secret".to_owned(),
            }),
            skills: Vec::new(),
        })
        .await
        .unwrap();
    ensure(
        &session,
        THREAD,
        PermissionMode::ApprovalRequired,
        Tools::from_iter([]),
        None,
    )
    .await;
    turn(&session, THREAD, 1, PermissionMode::ApprovalRequired, "hi").await;
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Completed, "{events:#?}");
    assert_eq!(proxied.load(Ordering::SeqCst), 0, "the proxy saw a request");
    assert!(fake.all().iter().any(
        |r| r.path == "/mcp" && r.header("authorization") == Some("Bearer thread-token-secret")
    ));
}

#[tokio::test]
async fn a_conversation_with_a_torn_last_line_resumes_and_stays_readable() {
    let fake = Fake::start(scripted(vec![say("r1"), say("r2")])).await;
    let rig = rig(&fake);
    let mode = PermissionMode::FullAccess;
    let mut session = rig.open().await;
    let native = ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "first question").await;
    until_end(&mut session.events).await;
    session.runtime.close().await;
    // A crash in the middle of writing a line.
    let file = rig.conversations().join(format!("{native}.jsonl"));
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str("{\"id\":99,\"parent\":4,\"type\":\"mess");
    std::fs::write(&file, text).unwrap();

    for (n, question) in [(2, "second question"), (3, "third question")] {
        let mut session = rig.open().await;
        ensure(&session, THREAD, mode, Tools::all(), Some(&native)).await;
        turn(&session, THREAD, n, mode, question).await;
        let events = until_end(&mut session.events).await;
        assert_eq!(outcome(&events), TurnOutcome::Completed, "{events:#?}");
        session.runtime.close().await;
    }
    let seen = history_text(fake.chats().last().unwrap());
    assert!(seen.contains("first question") && seen.contains("second question"));
}

#[tokio::test]
async fn a_call_a_crash_left_unanswered_does_not_make_later_requests_invalid() {
    let fake = Fake::start(scripted(vec![say("r1"), say("r2")])).await;
    let rig = rig(&fake);
    let mode = PermissionMode::FullAccess;
    let mut session = rig.open().await;
    let native = ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "first question").await;
    until_end(&mut session.events).await;
    session.runtime.close().await;
    // The process died after the model asked for a call and before it ran.
    let file = rig.conversations().join(format!("{native}.jsonl"));
    let mut text = std::fs::read_to_string(&file).unwrap();
    let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    let id = last["id"].as_u64().unwrap();
    let asked = json!({"id": id + 1, "parent": id, "type": "message", "message": {
        "role": "assistant", "text": "",
        "tool_calls": [{"id": "lostcall1", "name": "read", "arguments": "{}"}]}});
    writeln!(text, "{asked}").unwrap();
    std::fs::write(&file, text).unwrap();

    let mut session = rig.open().await;
    ensure(&session, THREAD, mode, Tools::all(), Some(&native)).await;
    turn(&session, THREAD, 2, mode, "second question").await;
    until_end(&mut session.events).await;
    let sent = &fake.chats()[1];
    let wire = sent.body["messages"].as_array().unwrap();
    let asked = wire
        .iter()
        .position(|m| m["tool_calls"][0]["id"] == "lostcall1")
        .expect("the call is in the request");
    assert_eq!(wire[asked + 1]["role"], "tool");
    assert_eq!(wire[asked + 1]["tool_call_id"], "lostcall1");
    assert_eq!(wire[asked + 2]["role"], "user");
}

#[tokio::test]
async fn a_resumed_id_that_is_a_path_is_a_broken_thread_and_reads_nothing() {
    let fake = Fake::start(scripted(vec![])).await;
    let rig = rig(&fake);
    // A file outside the conversations folder that looks like a conversation.
    let outside = rig.dir.path().join("outside.jsonl");
    std::fs::write(&outside, "not a conversation\n").unwrap();
    let session = rig.open().await;
    for bad in ["../../outside", "a/b", "", "x.y"] {
        let err = session
            .runtime
            .ensure_thread(EnsureThread {
                thread: THREAD,
                model: model(),
                permission_mode: PermissionMode::FullAccess,
                tools: Tools::all(),
                resume: Some(botd_harness::domain::NativeThreadRef(bad.to_owned())),
            })
            .await
            .expect_err("a path is not a conversation id");
        assert!(err.to_string().contains("not a conversation id"), "{err}");
    }
    assert_eq!(
        std::fs::read_to_string(&outside).unwrap(),
        "not a conversation\n"
    );
}

#[tokio::test]
async fn a_stream_cut_before_its_end_fails_the_turn_and_runs_no_half_call() {
    check_cut_stream(Api::Mistral, Some("sk-test-key")).await;
}

#[tokio::test]
async fn keyless_openai_never_runs_a_truncated_tool_call() {
    check_cut_stream(Api::Openai, None).await;
}

async fn check_cut_stream(api: Api, key: Option<&str>) {
    let cut = Reply::Sse(
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call00001\",\"function\":{\"name\":\"bash\",\"arguments\":\"{\\\"command\\\":\\\"touch ran\\\"}\"}}]}}]}\n\n".to_owned(),
    );
    let fake = Fake::start(scripted(vec![cut])).await;
    let rig = rig_with(api, fake.url(), key, None);
    let mut session = rig.open().await;
    let mode = PermissionMode::FullAccess;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "go").await;
    let events = until_end(&mut session.events).await;
    assert!(
        matches!(outcome(&events), TurnOutcome::Failed { .. }),
        "{events:#?}"
    );
    assert!(!rig.cwd.join("ran").exists());
}

#[tokio::test]
async fn a_last_event_with_no_blank_line_after_it_still_counts() {
    let body = format!(
        "data: {}\n\ndata: {}",
        json!({"choices": [{"index": 0, "delta": {"content": "all of it"}}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
    );
    let fake = Fake::start(scripted(vec![Reply::Sse(body)])).await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    let mode = PermissionMode::FullAccess;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "go").await;
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Completed, "{events:#?}");
    assert_eq!(replies(&events), ["all of it"]);
}

/// Runs a turn whose one tool call needs approval, and answers with the
/// summary the user was asked about.
async fn asked_summary(session: &mut Session) -> String {
    ensure(
        session,
        THREAD,
        PermissionMode::ApprovalRequired,
        Tools::all(),
        None,
    )
    .await;
    turn(session, THREAD, 1, PermissionMode::ApprovalRequired, "go").await;
    let (_, request, details) = until_request(&mut session.events).await;
    let RequestDetails::Approval { summary, .. } = details else {
        panic!("an approval");
    };
    session
        .runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "deny".to_owned(),
            },
        )
        .await
        .unwrap();
    until_end(&mut session.events).await;
    summary
}

#[tokio::test]
async fn the_approval_for_a_write_names_the_real_file_and_shows_what_goes_in_it() {
    let fake = Fake::start(scripted(vec![
        call(
            "call00001",
            "write",
            &json!({"path": "sub/../out.txt", "content": "hello world\nsecond line"}),
        ),
        say("ok"),
    ]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    let summary = asked_summary(&mut session).await;
    let real = rig.cwd.canonicalize().unwrap().join("out.txt");
    assert!(
        summary.starts_with(&format!("write {}", real.display())),
        "{summary}"
    );
    assert!(!summary.contains(".."), "{summary}");
    assert!(summary.contains("creates the file"), "{summary}");
    assert!(
        summary.contains("+ hello world\n+ second line"),
        "{summary}"
    );
}

#[tokio::test]
async fn the_approval_for_an_edit_through_a_symlink_names_its_target_and_shows_the_change() {
    let fake = Fake::start(scripted(vec![
        call(
            "call00001",
            "edit",
            &json!({"path": "link.txt", "edits": [{"old_text": "alpha", "new_text": "omega"}]}),
        ),
        say("ok"),
    ]))
    .await;
    let rig = rig(&fake);
    std::fs::write(rig.dir.path().join("target.txt"), "alpha\n").unwrap();
    std::os::unix::fs::symlink(rig.dir.path().join("target.txt"), rig.cwd.join("link.txt"))
        .unwrap();
    let mut session = rig.open().await;
    let summary = asked_summary(&mut session).await;
    let real = rig.dir.path().canonicalize().unwrap().join("target.txt");
    assert!(
        summary.starts_with(&format!("edit {}", real.display())),
        "{summary}"
    );
    assert!(
        summary.contains("- alpha") && summary.contains("+ omega"),
        "{summary}"
    );
}

#[tokio::test]
async fn a_long_write_is_shown_cut_short() {
    let long = "x".repeat(10_000);
    let fake = Fake::start(scripted(vec![
        call(
            "call00001",
            "write",
            &json!({"path": "big.txt", "content": long}),
        ),
        say("ok"),
    ]))
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    let summary = asked_summary(&mut session).await;
    assert!(summary.len() < 2500, "{}", summary.len());
    assert!(summary.contains("10000 bytes"), "{summary}");
}

/// A model that asks to fetch `url`, then answers. The result of the fetch
/// is what the second request carries.
async fn fetched(
    fetch_allow: &[&str],
    url_of: impl Fn(u16) -> String + Send + Sync + 'static,
) -> String {
    let chat = AtomicUsize::new(0);
    let port = Arc::new(std::sync::atomic::AtomicU16::new(0));
    let seen_port = Arc::clone(&port);
    let fake = Fake::start(move |req| {
        if req.path == "/page" {
            return Reply::Status(200, "the page text".to_owned());
        }
        match chat.fetch_add(1, Ordering::SeqCst) {
            0 => call(
                "call00001",
                "fetch",
                &json!({"url": url_of(seen_port.load(Ordering::SeqCst))}),
            ),
            _ => say("done"),
        }
    })
    .await;
    port.store(fake.addr.port(), Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let mut settings = settings_for(Api::Openai, &fake, None, &dir.path().join("data"));
    // The profile's own API is at a name, so its host is not the address.
    settings.base_url = format!("http://localhost:{}/v1", fake.addr.port());
    settings.fetch_allow = fetch_allow.iter().map(|h| (*h).to_owned()).collect();
    let driver =
        botd_harness_botd::driver(ProfileId("api".to_owned()), settings, ledger_in(&dir)).unwrap();
    let mut session = driver
        .open_session(OpenSession {
            cwd,
            thread: THREAD,
            trusted: false,
            tools: None,
            skills: Vec::new(),
        })
        .await
        .unwrap();
    let mode = PermissionMode::FullAccess;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "fetch it").await;
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Completed, "{events:#?}");
    history_text(&fake.chats()[1])
}

#[tokio::test]
async fn fetch_reaches_the_api_s_own_host_and_not_another_local_address() {
    let own = fetched(&[], |port| format!("http://localhost:{port}/page")).await;
    assert!(own.contains("the page text"), "{own}");
    let other = fetched(&[], |port| format!("http://127.0.0.1:{port}/page")).await;
    assert!(!other.contains("the page text"), "{other}");
    assert!(other.contains("fetch does not reach"), "{other}");
}

#[tokio::test]
async fn fetch_allow_adds_a_host_fetch_may_reach() {
    let allowed = fetched(&["127.0.0.1"], |port| {
        format!("http://127.0.0.1:{port}/page")
    })
    .await;
    assert!(allowed.contains("the page text"), "{allowed}");
}

/// A model that makes one tool call. What the call came back with is in
/// the request the loop sends next.
async fn one_call(
    protected: Vec<PathBuf>,
    rig_dir: &TempDir,
    cwd: &Path,
    name: &str,
    args: Value,
) -> String {
    let fake = Fake::start(scripted(vec![call("call00001", name, &args), say("done")])).await;
    let mut settings = settings_for(Api::Openai, &fake, None, &rig_dir.path().join("data"));
    settings.protected_files = protected;
    let driver =
        botd_harness_botd::driver(ProfileId("api".to_owned()), settings, ledger_in(rig_dir))
            .unwrap();
    let mut session = driver
        .open_session(OpenSession {
            cwd: cwd.to_owned(),
            thread: THREAD,
            trusted: false,
            tools: None,
            skills: Vec::new(),
        })
        .await
        .unwrap();
    let mode = PermissionMode::FullAccess;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "go").await;
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Completed, "{events:#?}");
    history_text(&fake.chats()[1])
}

#[tokio::test]
async fn the_file_tools_refuse_another_instances_key_file_however_it_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let key = dir.path().join("other-key");
    std::fs::write(&key, "sk-other-profile-key\n").unwrap();
    std::os::unix::fs::symlink(&key, cwd.join("innocent.txt")).unwrap();
    let cases = [
        ("read", json!({"path": key})),
        ("read", json!({"path": "innocent.txt"})),
        ("read", json!({"path": "../other-key"})),
        ("grep", json!({"pattern": "sk-", "path": key})),
        ("grep", json!({"pattern": "sk-", "path": dir.path()})),
        ("write", json!({"path": key, "content": "x"})),
        (
            "edit",
            json!({"path": key, "edits": [{"old_text": "sk", "new_text": "x"}]}),
        ),
    ];
    for (name, args) in cases {
        let seen = one_call(vec![key.clone()], &dir, &cwd, name, args.clone()).await;
        assert!(
            !seen.contains("sk-other-profile-key"),
            "{name} {args}: {seen}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(&key).unwrap(),
        "sk-other-profile-key\n"
    );
    // A file the guard does not close still reads.
    std::fs::write(cwd.join("fine.txt"), "all good\n").unwrap();
    let seen = one_call(vec![key], &dir, &cwd, "read", json!({"path": "fine.txt"})).await;
    assert!(seen.contains("all good"), "{seen}");
}

#[tokio::test]
async fn the_file_tools_refuse_the_memory_of_the_daemon_process() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    for path in [
        "/proc/self/environ".to_owned(),
        format!("/proc/{}/environ", std::process::id()),
        "/proc/self/cmdline".to_owned(),
    ] {
        let seen = one_call(vec![], &dir, &cwd, "read", json!({"path": path})).await;
        assert!(seen.contains("out of reach"), "{path}: {seen}");
    }
}

#[tokio::test]
async fn no_key_or_token_reaches_the_model_through_a_tool_result() {
    let chat = AtomicUsize::new(0);
    let fake = Fake::start(move |req| {
        if req.path == "/page" {
            return Reply::Status(
                200,
                "own sk-test-key, other sk-other-profile-key, token thread-token-secret".to_owned(),
            );
        }
        if req.path == "/mcp" {
            let id = req.body["id"].clone();
            return match req.body["method"].as_str().unwrap_or_default() {
                "initialize" => Reply::Json(json!({"jsonrpc": "2.0", "id": id, "result": {}})),
                "tools/list" => {
                    Reply::Json(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": []}}))
                }
                _ => Reply::Status(202, String::new()),
            };
        }
        let port = req.header("host").unwrap_or_default().to_owned();
        match chat.fetch_add(1, Ordering::SeqCst) {
            0 => call(
                "call00001",
                "fetch",
                &json!({"url": format!("http://{port}/page")}),
            ),
            1 => call(
                "call00002",
                "bash",
                &json!({"command": "echo shell sk-other-profile-key"}),
            ),
            _ => say("done"),
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("project");
    std::fs::create_dir(&cwd).unwrap();
    let mut settings = settings_for(
        Api::Mistral,
        &fake,
        Some("sk-test-key"),
        &dir.path().join("data"),
    );
    settings.secrets = vec!["sk-other-profile-key".to_owned()];
    let driver =
        botd_harness_botd::driver(ProfileId("api".to_owned()), settings, ledger_in(&dir)).unwrap();
    let mut session = driver
        .open_session(OpenSession {
            cwd,
            thread: THREAD,
            trusted: false,
            tools: Some(ToolEndpoint {
                url: format!("http://{}/mcp", fake.addr),
                token: "thread-token-secret".to_owned(),
            }),
            skills: Vec::new(),
        })
        .await
        .unwrap();
    let mode = PermissionMode::FullAccess;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "go").await;
    let events = until_end(&mut session.events).await;
    let dumped = format!("{events:#?}");
    let sent = history_text(fake.chats().last().unwrap());
    let kept = std::fs::read_dir(dir.path().join("data/conversations/api"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect::<String>();
    for (what, text) in [("request", &sent), ("events", &dumped), ("file", &kept)] {
        for secret in ["sk-test-key", "sk-other-profile-key", "thread-token-secret"] {
            // The model's own words in the scripted call carry the command, so
            // look only at what came back.
            let came_back = text.replace("echo shell sk-other-profile-key", "");
            assert!(!came_back.contains(secret), "{what} has {secret}: {text}");
        }
    }
    assert!(sent.contains("[redacted]"), "{sent}");
    assert!(sent.contains("shell [redacted]"), "{sent}");
}

#[tokio::test]
async fn a_fetch_in_approval_required_waits_for_the_user_and_a_denial_keeps_it_from_running() {
    let chat = AtomicUsize::new(0);
    let fake = Fake::start(move |req| {
        if req.path == "/page" {
            return Reply::Status(200, "the page text".to_owned());
        }
        let host = req.header("host").unwrap_or_default().to_owned();
        match chat.fetch_add(1, Ordering::SeqCst) {
            0 => call(
                "call00001",
                "fetch",
                &json!({"url": format!("http://{host}/page")}),
            ),
            _ => say("I was denied"),
        }
    })
    .await;
    let rig = rig(&fake);
    let mut session = rig.open().await;
    let mode = PermissionMode::ApprovalRequired;
    ensure(&session, THREAD, mode, Tools::all(), None).await;
    turn(&session, THREAD, 1, mode, "read the page").await;
    let (_, request, details) = until_request(&mut session.events).await;
    let RequestDetails::Approval { summary, .. } = details else {
        panic!("an approval");
    };
    assert_eq!(summary, format!("fetch http://{}/page", fake.addr));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(fake.all().iter().all(|r| r.path != "/page"));
    session
        .runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "deny".to_owned(),
            },
        )
        .await
        .unwrap();
    let events = until_end(&mut session.events).await;
    assert_eq!(outcome(&events), TurnOutcome::Completed);
    assert!(fake.all().iter().all(|r| r.path != "/page"));
    assert!(history_text(&fake.chats()[1]).contains("denied"));
}

#[tokio::test]
async fn a_fork_of_a_closed_thread_keeps_both_histories_separate_on_reopen() {
    let fake = Fake::start(scripted(vec![
        say("shared reply"),
        say("parent reply"),
        say("child reply"),
        say("parent later"),
        say("child later"),
    ]))
    .await;
    let rig = rig_with(Api::Openai, fake.url(), None, None);
    let mode = PermissionMode::ApprovalRequired;
    let child = ThreadId::from_u128(0x78);
    let mut original = rig.open().await;
    let parent_id = ensure(&original, THREAD, mode, Tools::all(), None).await;
    for (n, prompt) in [(1, "shared prompt"), (2, "parent prompt")] {
        turn(&original, THREAD, n, mode, prompt).await;
        assert_eq!(
            outcome(&until_end(&mut original.events).await),
            TurnOutcome::Completed
        );
    }
    original.runtime.close().await;
    drop(original);

    // No thread is hosted here. The fork must find the source on disk.
    let fork = rig.open().await;
    let child_id = fork
        .runtime
        .fork(ForkThread {
            source: THREAD,
            up_to: Some(TurnId::from_u128(1)),
            target: child,
        })
        .await
        .unwrap()
        .0;
    assert_ne!(parent_id, child_id);
    fork.runtime.close().await;
    drop(fork);

    for (thread, id, n, prompt) in [
        (child, &child_id, 3, "child prompt"),
        (THREAD, &parent_id, 4, "parent follow-up"),
        (child, &child_id, 5, "child follow-up"),
    ] {
        let mut reopened = rig.open().await;
        assert_eq!(
            ensure(&reopened, thread, mode, Tools::all(), Some(id)).await,
            *id
        );
        turn(&reopened, thread, n, mode, prompt).await;
        assert_eq!(
            outcome(&until_end(&mut reopened.events).await),
            TurnOutcome::Completed
        );
        reopened.runtime.close().await;
    }
    let chats = fake.chats();
    assert_eq!(chats.len(), 5);
    let initial = history_text(&chats[2]);
    assert!(initial.contains("shared reply") && initial.contains("child prompt"));
    assert!(!initial.contains("parent prompt") && !initial.contains("parent reply"));
    for (index, own, other) in [(3, "parent", "child"), (4, "child", "parent")] {
        let history = history_text(&chats[index]);
        for marker in ["shared prompt", "shared reply"] {
            assert_eq!(history.matches(marker).count(), 1, "{marker}");
        }
        for suffix in ["prompt", "reply", "follow-up", "later"] {
            assert!(!history.contains(&format!("{other} {suffix}")));
        }
        for suffix in ["prompt", "reply", "follow-up"] {
            assert!(history.contains(&format!("{own} {suffix}")));
        }
    }
}
