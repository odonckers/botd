//! The server on its socket, spoken to frame by frame: what the test
//! binaries that start one share.

#![allow(dead_code, reason = "each test binary uses part of the support")]

use std::time::Duration;

use botd_config::{Location, Sources, XdgPaths};
use botd_domain::{CommandId, ProjectId};
use botd_engine::testing::TestDatabase;
use botd_protocol::codec::{self, Decoded};
use botd_protocol::{
    CallId, ClientFrame, ClientHello, ErrorCode, PROTOCOL_VERSION, RequestBody, RequestFrame,
    ResponseBody, Role, ServerFrame, SnapshotBody, SubscriptionId, Target,
};
use botd_server::Server;
use tokio::net::UnixStream;
use tokio::sync::oneshot;

const PATIENCE: Duration = Duration::from_secs(30);

pub struct Running {
    pub _dir: tempfile::TempDir,
    pub db: Option<TestDatabase>,
    pub paths: XdgPaths,
    pub stop: Option<oneshot::Sender<()>>,
    pub task: Option<tokio::task::JoinHandle<()>>,
    /// Applies a configuration loaded again.
    pub live: botd_server::LiveKeys,
}

impl Running {
    pub async fn start() -> Self {
        Self::start_on(Some(TestDatabase::new())).await
    }

    /// A server on `db`, or on the PostgreSQL it runs itself.
    pub async fn start_on(db: Option<TestDatabase>) -> Self {
        let (dir, paths, config) = setup(db.as_ref(), &[]);
        Self::boot(dir, db, paths, &config, Harness::None).await
    }

    /// A server with a fake profile, which bots need to run on.
    pub async fn start_with_profile() -> Self {
        let db = TestDatabase::new();
        let (dir, paths, config) = setup(Some(&db), &[]);
        Self::boot(dir, Some(db), paths, &config, Harness::Idle).await
    }

    /// A server whose fake profile holds each session open, and
    /// logs the tool endpoint it was given.
    pub async fn start_with_held_sessions() -> Self {
        let db = TestDatabase::new();
        let (dir, paths, config) = setup(Some(&db), &[]);
        Self::boot(dir, Some(db), paths, &config, Harness::Held).await
    }

    /// A server with a fake profile and these settings.
    pub async fn start_with_flags(flags: &[String]) -> Self {
        let db = TestDatabase::new();
        let (dir, paths, config) = setup(Some(&db), flags);
        Self::boot(dir, Some(db), paths, &config, Harness::Idle).await
    }

    pub async fn boot(
        dir: tempfile::TempDir,
        db: Option<TestDatabase>,
        paths: XdgPaths,
        config: &botd_config::Config,
        profile: Harness,
    ) -> Self {
        let log = fake_log(&paths);
        let server = Server::start(&paths, config, |ledger| match profile {
            Harness::None => Vec::new(),
            Harness::Idle => vec![fake_driver(ledger, None)],
            Harness::Pair => vec![
                fake_driver(ledger, None),
                named_driver(ledger, None, "other"),
            ],
            Harness::HeldPair => vec![
                fake_driver(ledger, Some(log.clone())),
                named_driver(ledger, Some(log.with_file_name("other.log")), "other"),
            ],
            Harness::Streaming => vec![scripted_driver(
                ledger,
                Some(log),
                "fake",
                "started\nstream first second\nhang",
            )],
            Harness::Held => vec![fake_driver(ledger, Some(log))],
        })
        .await
        .unwrap();
        let live = server.live_keys();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(server.run(async {
            let _ = stopped.await;
        }));
        Self {
            _dir: dir,
            db,
            paths,
            stop: Some(stop),
            task: Some(task),
            live,
        }
    }

    /// Stops the server and starts another on what it left.
    pub async fn restart(self) -> Self {
        self.restart_with(&[]).await
    }

    /// Stops the server and starts another on what it left, with `flags`.
    pub async fn restart_with(mut self, flags: &[String]) -> Self {
        let _ = self.stop.take().unwrap().send(());
        self.task.take().unwrap().await.unwrap();
        let Self {
            _dir: dir,
            db,
            paths,
            live,
            ..
        } = self;
        // It holds the engine, and the ledger is free only without one.
        drop(live);
        let config = botd_config::load(&Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[
                "store.durability=normal".to_owned(),
                format!("store.database={}", db.as_ref().unwrap().url()),
            ]
            .into_iter()
            .chain(flags.iter().cloned())
            .collect::<Vec<_>>(),
        })
        .unwrap()
        .config;
        Self::boot(dir, db, paths, &config, Harness::Idle).await
    }

    /// The database the server runs on, if the test made one.
    pub fn database(&self) -> Option<&TestDatabase> {
        self.db.as_ref()
    }

    pub async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.task.take().unwrap().await.unwrap();
    }

    pub async fn raw(&self) -> UnixStream {
        UnixStream::connect(self.paths.path(Location::Socket))
            .await
            .unwrap()
    }

    /// A connection past the hello exchange.
    pub async fn connect(&self) -> UnixStream {
        let mut stream = self.raw().await;
        send(&mut stream, &hello(PROTOCOL_VERSION)).await;
        match recv(&mut stream).await {
            ServerFrame::Hello(hello) => assert_eq!(hello.role, Role::Operator),
            other => panic!("{other:?}"),
        }
        stream
    }
}

/// Where the held fake logs, in the server's state directory.
pub fn fake_log(paths: &XdgPaths) -> std::path::PathBuf {
    paths.dir(botd_config::Dir::State).join("fake.log")
}

/// Which profiles a server has.
#[derive(Clone, Copy)]
pub enum Harness {
    None,
    /// A fake whose process exits at once, so no turn runs on it.
    Idle,
    /// Two idle profiles for testing profile changes without a provider.
    Pair,
    /// A fake whose turns start and never end, so a session stays open and
    /// holds its token, and which logs the endpoint it was given.
    Held,
    /// Two held fake profiles with independent session logs.
    HeldPair,
    /// A fake that sends two word deltas and stays open.
    Streaming,
}

/// Runs this test binary as the fake harness when it was started as one.
/// Each test binary that holds sessions open names it in a test of its own.
pub fn fake_harness() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

/// A profile named `fake`.
pub fn fake_driver(
    ledger: &std::sync::Arc<botd_engine::ProcessLedger>,
    log: Option<std::path::PathBuf>,
) -> std::sync::Arc<dyn botd_engine::HarnessDriver> {
    named_driver(ledger, log, "fake")
}

fn named_driver(
    ledger: &std::sync::Arc<botd_engine::ProcessLedger>,
    log: Option<std::path::PathBuf>,
    name: &str,
) -> std::sync::Arc<dyn botd_engine::HarnessDriver> {
    scripted_driver(ledger, log, name, "started\nhang")
}

fn scripted_driver(
    ledger: &std::sync::Arc<botd_engine::ProcessLedger>,
    log: Option<std::path::PathBuf>,
    name: &str,
    script: &str,
) -> std::sync::Arc<dyn botd_engine::HarnessDriver> {
    let (program, script) = match log {
        Some(_) => (
            botd_engine::fake::FakeProgram {
                program: std::env::current_exe().unwrap(),
                args: ["fake_harness", "--exact", "--nocapture", "--test-threads=1"]
                    .map(str::to_owned)
                    .to_vec(),
            },
            script,
        ),
        None => (
            botd_engine::fake::FakeProgram {
                program: "/bin/false".into(),
                args: Vec::new(),
            },
            "",
        ),
    };
    std::sync::Arc::new(botd_engine::fake::FakeDriver::new(
        botd_domain::ProfileId(name.to_owned()),
        program,
        script,
        log,
        std::sync::Arc::clone(ledger),
    ))
}

/// A directory of its own with the XDG layout in it, and the configuration
/// for a server there, on `db` if there is one. `flags` are settings.
pub fn setup(
    db: Option<&TestDatabase>,
    flags: &[String],
) -> (tempfile::TempDir, XdgPaths, botd_config::Config) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let paths = XdgPaths::resolve(&root, |name| {
        name.strip_prefix("XDG_")
            .map(|n| root.join(n.to_lowercase()).into_os_string())
    })
    .unwrap();
    let mut all = vec!["store.durability=normal".to_owned()];
    all.extend(db.iter().map(|db| format!("store.database={}", db.url())));
    all.extend(flags.iter().cloned());
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &all,
    })
    .unwrap()
    .config;
    (dir, paths, config)
}

pub fn hello(protocol: u32) -> ClientFrame {
    ClientFrame::Hello(ClientHello {
        protocol,
        client: "wire test".to_owned(),
        token: None,
        pair: None,
    })
}

pub fn request(id: u64, body: RequestBody) -> ClientFrame {
    ClientFrame::Request(RequestFrame {
        id: CallId(id),
        body,
    })
}

pub async fn send(stream: &mut UnixStream, frame: &ClientFrame) {
    codec::write(stream, frame).await.unwrap();
}

/// The next frame that is not a heartbeat.
pub async fn recv(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> ServerFrame {
    loop {
        let frame = tokio::time::timeout(PATIENCE, codec::read::<ServerFrame>(stream))
            .await
            .expect("a frame in time")
            .unwrap();
        match frame {
            Some(Decoded::Frame(ServerFrame::Heartbeat)) => {}
            Some(Decoded::Frame(frame)) => return frame,
            other => panic!("{other:?}"),
        }
    }
}

pub const PROJECT: ProjectId = ProjectId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0001);

pub fn command(n: u128) -> CommandId {
    CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0000 + n)
}

/// Takes the shell subscription and returns its snapshot.
pub async fn shell_snapshot(
    client: &mut UnixStream,
    subscription: u64,
) -> botd_protocol::ShellSnapshot {
    send(
        client,
        &request(
            subscription,
            RequestBody::Subscribe {
                subscription: SubscriptionId(subscription),
                target: Target::Shell,
                after: None,
            },
        ),
    )
    .await;
    // The hub queues a snapshot and starts live delivery before the
    // connection sends its response. Fold updates that win that race.
    let (mut subscribed, mut snapshot, mut through) = (false, None, None);
    while !subscribed || snapshot.is_none() {
        match recv(client).await {
            ServerFrame::Response(r) if !subscribed => {
                assert_eq!(r.id, CallId(subscription));
                assert_eq!(r.body, ResponseBody::Subscribed { resumed: false });
                subscribed = true;
            }
            ServerFrame::Snapshot(s) if snapshot.is_none() => {
                assert_eq!(s.subscription, SubscriptionId(subscription));
                let SnapshotBody::Shell(shell) = s.body else {
                    panic!("expected a shell snapshot")
                };
                through = s.sequence;
                snapshot = Some(shell);
            }
            ServerFrame::Event(e) => {
                assert_eq!(e.subscription, SubscriptionId(subscription));
                assert_eq!(e.previous, through);
                assert!(through.is_none_or(|last| e.sequence > last));
                let botd_protocol::EventBody::Shell(event) = e.body else {
                    panic!("expected a shell event")
                };
                let shell = snapshot.as_mut().expect("snapshot before shell changes");
                for change in &event.changes {
                    shell.apply(change);
                }
                through = Some(e.sequence);
            }
            other => panic!("{other:?}"),
        }
    }
    snapshot.unwrap()
}

/// The shell as the server has it once `check` holds of it, read again
/// until it does.
pub async fn shell_where(
    running: &Running,
    check: impl Fn(&botd_protocol::ShellSnapshot) -> bool,
) -> botd_protocol::ShellSnapshot {
    let mut last = None;
    for _ in 0..300 {
        let mut client = running.connect().await;
        let shell = shell_snapshot(&mut client, 1).await;
        if check(&shell) {
            return shell;
        }
        last = Some(shell);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the shell never became what was waited for: {last:?}");
}

/// What `describe_server` answers.
pub async fn describe(running: &Running) -> botd_protocol::ServerInfo {
    let mut client = running.connect().await;
    send(
        &mut client,
        &request(1, RequestBody::DescribeServer { project: None }),
    )
    .await;
    match recv(&mut client).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Server(info) => info,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// One request on its own connection, answered.
pub async fn ask(running: &Running, body: RequestBody) -> ServerFrame {
    let mut client = running.connect().await;
    send(&mut client, &request(1, body)).await;
    recv(&mut client).await
}

pub fn submit(n: u128, bot: Option<&str>, prompt: &str) -> RequestBody {
    submit_as(command(n), bot, prompt, None)
}

pub fn submit_as(
    command_id: CommandId,
    bot: Option<&str>,
    prompt: &str,
    project: Option<botd_protocol::ProjectSelector>,
) -> RequestBody {
    RequestBody::SubmitTask {
        after: Vec::new(),
        command_id,
        prompt: prompt.to_owned(),
        bot: bot.map(|b| botd_domain::BotName::new(b).unwrap()),
        project,
        title: None,
    }
}

pub fn error_code(frame: &ServerFrame) -> ErrorCode {
    match frame {
        ServerFrame::Error(e) => e.code,
        other => panic!("not an error: {other:?}"),
    }
}

pub fn submitted(frame: ServerFrame) -> (botd_domain::TaskId, botd_domain::BotId) {
    match frame {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::TaskSubmitted { task, bot } => (task, bot),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// A session the held fake was opened for: the thread, the endpoint it was
/// given and its token.
pub struct Granted {
    pub thread: botd_domain::ThreadId,
    pub url: String,
    pub token: String,
}

/// What an HTTP request to the endpoint came back with.
pub struct Http {
    pub status: u16,
    pub body: String,
}

impl Running {
    /// The sessions the held fake opened with the endpoint, once there are
    /// `count` of them.
    pub async fn granted(&self, count: usize) -> Vec<Granted> {
        let log = fake_log(&self.paths);
        for _ in 0..300 {
            let lines: Vec<Granted> = std::fs::read_to_string(&log)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.strip_prefix("sent tools "))
                .map(|l| {
                    let mut parts = l.split(' ');
                    Granted {
                        thread: parts.next().unwrap().parse().unwrap(),
                        url: parts.next().unwrap().to_owned(),
                        token: parts.next().unwrap().to_owned(),
                    }
                })
                .collect();
            if lines.len() >= count {
                return lines;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the fake never logged {count} sessions with the endpoint");
    }
}

/// One HTTP/1.1 request to `url`, with the body as it is, then the answer
/// to the end of the connection.
pub async fn http(
    url: &str,
    token: Option<&str>,
    method: &str,
    path: &str,
    length: usize,
    body: &[u8],
) -> Http {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let host = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .unwrap();
    let mut stream = tokio::net::TcpStream::connect(host).await.unwrap();
    let auth = token.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{auth}\
         Content-Type: application/json\r\nContent-Length: {length}\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    let answer = String::from_utf8(answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Http {
        status,
        body: body.to_owned(),
    }
}

/// A JSON-RPC request to the endpoint as `who`: the status and the
/// message answered, if any.
pub async fn rpc(who: &Granted, message: &serde_json::Value) -> (u16, serde_json::Value) {
    let body = message.to_string();
    let answer = http(
        &who.url,
        Some(&who.token),
        "POST",
        "/mcp",
        body.len(),
        body.as_bytes(),
    )
    .await;
    let message = if answer.body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(&answer.body).unwrap()
    };
    (answer.status, message)
}

/// A tool called as `who`: whether it refused, and what it said, as JSON
/// when it did not.
pub async fn tool(
    who: &Granted,
    name: &str,
    arguments: serde_json::Value,
) -> (bool, serde_json::Value) {
    let message = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": arguments},
    });
    let (status, answer) = rpc(who, &message).await;
    assert_eq!(status, 200, "{answer}");
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().unwrap();
    let refused = result["isError"].as_bool().unwrap();
    let said = if refused {
        serde_json::Value::String(text.to_owned())
    } else {
        serde_json::from_str(text).unwrap()
    };
    (refused, said)
}

/// The names `tools/list` gives `who`.
pub async fn tool_names(who: &Granted) -> Vec<String> {
    let (status, answer) = rpc(
        who,
        &serde_json::json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"}),
    )
    .await;
    assert_eq!(status, 200);
    answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            assert!(t["description"].is_string() && t["inputSchema"]["type"] == "object");
            t["name"].as_str().unwrap().to_owned()
        })
        .collect()
}

/// A task handed to the default bot, once its standing thread has taken it
/// up, which is when an agent can call a tool.
pub async fn held_task(running: &Running) -> (botd_domain::TaskId, Granted) {
    let (task, _) = submitted(ask(running, submit(1, None, "Add a flag.")).await);
    let standing = running.granted(1).await.remove(0);
    shell_where(running, |s| {
        s.task(task)
            .is_some_and(|t| t.phase == botd_domain::TaskPhase::Working)
    })
    .await;
    (task, standing)
}

/// Starts a worker for `task` as `bot`, and answers its thread.
pub async fn start_worker(
    bot: &Granted,
    task: botd_domain::TaskId,
    prompt: &str,
) -> botd_domain::ThreadId {
    let (refused, said) = tool(
        bot,
        "start_worker",
        serde_json::json!({"task": task, "prompt": prompt}),
    )
    .await;
    assert!(!refused, "{said}");
    assert_eq!(said["task"], task.to_string());
    said["thread"].as_str().unwrap().parse().unwrap()
}
