//! The server on its socket, spoken to frame by frame.

use std::time::Duration;

use botd_config::{Location, Sources, XdgPaths};
use botd_domain::{CommandId, ProjectCommand, ProjectId};
use botd_engine::testing::TestDatabase;
use botd_protocol::codec::{self, Decoded};
use botd_protocol::{
    ActivityAnswer, ActivityFilter, ActivityQuery, CallId, ClientFrame, ClientHello,
    CommandOutcome, ErrorCode, PROTOCOL_VERSION, RequestBody, RequestFrame, ResponseBody,
    ResyncReason, Role, ServerFrame, ShellChange, SnapshotBody, SubscriptionId, Target,
};
use botd_server::Server;
use tokio::net::UnixStream;
use tokio::sync::oneshot;

const PATIENCE: Duration = Duration::from_secs(30);

struct Running {
    _dir: tempfile::TempDir,
    db: Option<TestDatabase>,
    paths: XdgPaths,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
    /// Applies a configuration loaded again.
    live: botd_server::LiveKeys,
}

impl Running {
    async fn start() -> Self {
        Self::start_on(Some(TestDatabase::new())).await
    }

    /// A server on `db`, or on the PostgreSQL it runs itself.
    async fn start_on(db: Option<TestDatabase>) -> Self {
        let (dir, paths, config) = setup(db.as_ref(), &[]);
        Self::boot(dir, db, paths, &config, Provider::None).await
    }

    /// A server with a fake provider instance, which bots need to run on.
    async fn start_with_provider() -> Self {
        let db = TestDatabase::new();
        let (dir, paths, config) = setup(Some(&db), &[]);
        Self::boot(dir, Some(db), paths, &config, Provider::Idle).await
    }

    /// A server whose fake provider instance holds each session open, and
    /// logs the tool endpoint it was given.
    async fn start_with_held_sessions() -> Self {
        let db = TestDatabase::new();
        let (dir, paths, config) = setup(Some(&db), &[]);
        Self::boot(dir, Some(db), paths, &config, Provider::Held).await
    }

    /// A server with a fake provider instance and these settings.
    async fn start_with_flags(flags: &[String]) -> Self {
        let db = TestDatabase::new();
        let (dir, paths, config) = setup(Some(&db), flags);
        Self::boot(dir, Some(db), paths, &config, Provider::Idle).await
    }

    async fn boot(
        dir: tempfile::TempDir,
        db: Option<TestDatabase>,
        paths: XdgPaths,
        config: &botd_config::Config,
        provider: Provider,
    ) -> Self {
        let log = fake_log(&paths);
        let server = Server::start(&paths, config, |ledger| match provider {
            Provider::None => Vec::new(),
            Provider::Idle => vec![fake_driver(ledger, None)],
            Provider::Held => vec![fake_driver(ledger, Some(log))],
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
    async fn restart(mut self) -> Self {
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
            ],
            key_names: None,
        })
        .unwrap()
        .config;
        Self::boot(dir, db, paths, &config, Provider::Idle).await
    }

    /// The database the server runs on, if the test made one.
    fn database(&self) -> Option<&TestDatabase> {
        self.db.as_ref()
    }

    async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.task.take().unwrap().await.unwrap();
    }

    async fn raw(&self) -> UnixStream {
        UnixStream::connect(self.paths.path(Location::Socket))
            .await
            .unwrap()
    }

    /// A connection past the hello exchange.
    async fn connect(&self) -> UnixStream {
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
fn fake_log(paths: &XdgPaths) -> std::path::PathBuf {
    paths.dir(botd_config::Dir::State).join("fake.log")
}

/// Which provider instances a server has.
#[derive(Clone, Copy)]
enum Provider {
    None,
    /// A fake whose process exits at once, so no turn runs on it.
    Idle,
    /// A fake whose turns start and never end, so a session stays open and
    /// holds its token, and which logs the endpoint it was given.
    Held,
}

/// Runs this test binary as the fake provider when it was started as one.
#[test]
fn fake_provider() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

/// A provider instance named `fake`.
fn fake_driver(
    ledger: &std::sync::Arc<botd_engine::ProcessLedger>,
    log: Option<std::path::PathBuf>,
) -> std::sync::Arc<dyn botd_engine::ProviderDriver> {
    let (program, script) = match log {
        Some(_) => (
            botd_engine::fake::FakeProgram {
                program: std::env::current_exe().unwrap(),
                args: [
                    "fake_provider",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ]
                .map(str::to_owned)
                .to_vec(),
            },
            "started\nhang",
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
        botd_domain::ProviderInstanceId("fake".to_owned()),
        program,
        script,
        log,
        std::sync::Arc::clone(ledger),
    ))
}

/// A directory of its own with the XDG layout in it, and the configuration
/// for a server there, on `db` if there is one. `flags` are settings.
fn setup(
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
        key_names: None,
    })
    .unwrap()
    .config;
    (dir, paths, config)
}

fn hello(protocol: u32) -> ClientFrame {
    ClientFrame::Hello(ClientHello {
        protocol,
        client: "wire test".to_owned(),
    })
}

fn request(id: u64, body: RequestBody) -> ClientFrame {
    ClientFrame::Request(RequestFrame {
        id: CallId(id),
        body,
    })
}

async fn send(stream: &mut UnixStream, frame: &ClientFrame) {
    codec::write(stream, frame).await.unwrap();
}

/// The next frame that is not a heartbeat.
async fn recv(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> ServerFrame {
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

const PROJECT: ProjectId = ProjectId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0001);

fn command(n: u128) -> CommandId {
    CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0000 + n)
}

#[tokio::test(flavor = "multi_thread")]
async fn hello_reports_the_log_and_another_version_is_refused() {
    let server = Running::start().await;

    let mut old = server.raw().await;
    send(&mut old, &hello(PROTOCOL_VERSION + 1)).await;
    match recv(&mut old).await {
        ServerFrame::Error(e) => {
            assert_eq!(e.code, ErrorCode::VersionMismatch);
            assert_eq!(e.id, None);
            assert!(e.message.contains("update the server"), "{}", e.message);
        }
        other => panic!("{other:?}"),
    }
    assert!(
        codec::read::<ServerFrame>(&mut old)
            .await
            .unwrap()
            .is_none(),
        "closed"
    );

    let mut early = server.raw().await;
    send(&mut early, &ClientFrame::Heartbeat).await;
    assert!(
        matches!(recv(&mut early).await, ServerFrame::Error(e) if e.code == ErrorCode::HelloRequired)
    );

    let mut client = server.raw().await;
    send(&mut client, &hello(PROTOCOL_VERSION)).await;
    let ServerFrame::Hello(hello) = recv(&mut client).await else {
        panic!("a hello")
    };
    assert_eq!(hello.protocol, PROTOCOL_VERSION);
    assert_eq!(hello.high_water, None, "an empty log");

    // A frame of a type the server does not know is skipped.
    let mut unknown = br#"{"type":"from_the_future"}"#.to_vec();
    let mut framed = u32::try_from(unknown.len()).unwrap().to_be_bytes().to_vec();
    framed.append(&mut unknown);
    tokio::io::AsyncWriteExt::write_all(&mut client, &framed)
        .await
        .unwrap();
    send(&mut client, &request(1, RequestBody::DescribeServer)).await;
    match recv(&mut client).await {
        ServerFrame::Response(r) => {
            assert_eq!(r.id, CallId(1));
            assert!(matches!(r.body, ResponseBody::Server(info) if info.providers.is_empty()));
        }
        other => panic!("{other:?}"),
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_and_its_retry_reach_subscribers_once() {
    let server = Running::start().await;
    let mut client = server.connect().await;
    let subscription = SubscriptionId(1);
    send(
        &mut client,
        &request(
            1,
            RequestBody::Subscribe {
                subscription,
                target: Target::Shell,
                after: None,
            },
        ),
    )
    .await;
    // The snapshot may come before the response.
    let (mut subscribed, mut snapshot) = (false, false);
    while !(subscribed && snapshot) {
        match recv(&mut client).await {
            ServerFrame::Response(r) => {
                assert_eq!(r.body, ResponseBody::Subscribed { resumed: false });
                subscribed = true;
            }
            ServerFrame::Snapshot(s) => {
                assert_eq!(s.sequence, None);
                assert!(matches!(s.body, SnapshotBody::Shell(shell) if shell.projects.is_empty()));
                snapshot = true;
            }
            other => panic!("{other:?}"),
        }
    }
    let create = RequestBody::ProjectCommand {
        project: PROJECT,
        command_id: command(1),
        command: ProjectCommand::Create {
            title: "demo".to_owned(),
            root: "/srv/demo".to_owned(),
        },
    };
    send(&mut client, &request(2, create.clone())).await;
    let mut outcome = None;
    let mut event = None;
    while outcome.is_none() || event.is_none() {
        match recv(&mut client).await {
            ServerFrame::Response(r) => outcome = Some(r.body),
            ServerFrame::Event(e) => event = Some(e),
            other => panic!("{other:?}"),
        }
    }
    let first = ResponseBody::Outcome(CommandOutcome::Accepted {
        events: 1,
        through: Some(botd_domain::Sequence(1)),
    });
    assert_eq!(outcome.unwrap(), first);
    let event = event.unwrap();
    assert_eq!((event.sequence.0, event.previous), (1, None));
    let botd_protocol::EventBody::Shell(shell) = event.body else {
        panic!("a shell event")
    };
    assert!(
        matches!(&shell.changes[..], [ShellChange::ProjectUpserted { project }] if project.root == "/srv/demo")
    );

    // The retry answers the first outcome and publishes nothing.
    send(&mut client, &request(3, create)).await;
    match recv(&mut client).await {
        ServerFrame::Response(r) => assert_eq!((r.id, r.body), (CallId(3), first)),
        other => panic!("{other:?}"),
    }
    server.stop().await;
}

#[expect(clippy::too_many_lines, reason = "two clients in one story")]
#[tokio::test(flavor = "multi_thread")]
async fn a_subscriber_that_stops_reading_is_told_to_resync() {
    let server = Running::start().await;
    let mut slow = server.connect().await;
    let subscription = SubscriptionId(9);
    send(
        &mut slow,
        &request(
            1,
            RequestBody::Subscribe {
                subscription,
                target: Target::Shell,
                after: None,
            },
        ),
    )
    .await;

    // Another client renames the project many times while `slow` reads
    // nothing. Commands are pipelined, then their answers read.
    let fast = server.connect().await;
    // Long titles, so the socket's own buffers hold few frames.
    let renames: u64 = 1300;
    let pad = "x".repeat(2000);
    // `slow` keeps the connection alive with heartbeats while it reads
    // nothing; what else it sends goes through `to_slow`.
    let (mut slow_reader, mut slow_writer) = slow.into_split();
    let (to_slow, mut outgoing) = tokio::sync::mpsc::unbounded_channel::<ClientFrame>();
    tokio::spawn(async move {
        loop {
            let frame = tokio::select! {
                frame = outgoing.recv() => match frame {
                    Some(frame) => frame,
                    None => return,
                },
                () = tokio::time::sleep(Duration::from_secs(5)) => ClientFrame::Heartbeat,
            };
            if codec::write(&mut slow_writer, &frame).await.is_err() {
                return;
            }
        }
    });
    {
        let mut frames = Vec::new();
        frames.extend(
            codec::encode(&request(
                0,
                RequestBody::ProjectCommand {
                    project: PROJECT,
                    command_id: command(0),
                    command: ProjectCommand::Create {
                        title: "t".to_owned(),
                        root: "/srv".to_owned(),
                    },
                },
            ))
            .unwrap(),
        );
        for n in 1..=renames {
            frames.extend(
                codec::encode(&request(
                    n,
                    RequestBody::ProjectCommand {
                        project: PROJECT,
                        command_id: command(u128::from(n)),
                        command: ProjectCommand::Rename {
                            title: format!("title {n} {pad}"),
                        },
                    },
                ))
                .unwrap(),
            );
        }
        let (mut reader, mut writer) = fast.into_split();
        let writing = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut writer, &frames)
                .await
                .unwrap();
            // Then heartbeats, so a loaded machine does not make it look silent.
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if codec::write(&mut writer, &ClientFrame::Heartbeat)
                    .await
                    .is_err()
                {
                    return;
                }
            }
        });
        let mut answered = 0;
        while answered <= renames {
            match codec::read::<ServerFrame>(&mut reader).await.unwrap() {
                Some(Decoded::Frame(ServerFrame::Response(_))) => answered += 1,
                Some(Decoded::Frame(ServerFrame::Heartbeat)) => {}
                other => panic!("{other:?}"),
            }
        }
        writing.abort();
    }

    // `slow` gets a bounded run of frames, then is told to resync.
    let mut frames = 0;
    let reason = loop {
        match recv(&mut slow_reader).await {
            ServerFrame::Resync(r) => {
                assert_eq!(r.subscription, subscription);
                break r.reason;
            }
            _ => frames += 1,
        }
    };
    assert_eq!(reason, ResyncReason::Behind);
    assert!(
        frames < usize::try_from(renames).unwrap(),
        "{frames} frames were buffered"
    );

    // Subscribing again gives a snapshot, and the events after it reach
    // the latest state.
    to_slow
        .send(request(
            2,
            RequestBody::Subscribe {
                subscription,
                target: Target::Shell,
                after: None,
            },
        ))
        .unwrap();
    let snapshot = loop {
        if let ServerFrame::Snapshot(s) = recv(&mut slow_reader).await {
            break s;
        }
    };
    let SnapshotBody::Shell(mut shell) = snapshot.body else {
        panic!("a shell snapshot")
    };
    let mut at = snapshot.sequence;
    let last = format!("title {renames} {pad}");
    while shell.projects[0].title != last {
        let ServerFrame::Event(event) = recv(&mut slow_reader).await else {
            continue;
        };
        assert_eq!(event.previous, at);
        at = Some(event.sequence);
        let botd_protocol::EventBody::Shell(changes) = event.body else {
            panic!("a shell event")
        };
        changes.changes.iter().for_each(|c| shell.apply(c));
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_an_unknown_method_is_refused_and_the_connection_stays() {
    let server = Running::start().await;
    let mut stream = server.connect().await;
    let raw = br#"{"type":"request","id":7,"body":{"method":"list_devices"}}"#;
    let mut frame = u32::try_from(raw.len()).unwrap().to_be_bytes().to_vec();
    frame.extend_from_slice(raw);
    tokio::io::AsyncWriteExt::write_all(&mut stream, &frame)
        .await
        .unwrap();
    match recv(&mut stream).await {
        ServerFrame::Error(e) => {
            assert_eq!(e.id, Some(CallId(7)));
            assert_eq!(e.code, ErrorCode::UnknownMethod);
        }
        other => panic!("{other:?}"),
    }
    send(&mut stream, &request(8, RequestBody::DescribeServer)).await;
    match recv(&mut stream).await {
        ServerFrame::Response(r) => assert_eq!(r.id, CallId(8)),
        other => panic!("{other:?}"),
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_sends_requests_and_reads_nothing_is_stopped_being_read() {
    let server = Running::start().await;
    let mut stream = server.connect().await;
    let frame = codec::encode(&request(1, RequestBody::DescribeServer)).unwrap();
    let flood: Vec<u8> = frame.repeat(200_000);
    // The server stops reading once its in-flight requests and its queue
    // are full, so writing stalls while nobody reads answers. Without a
    // bound it reads on, however slowly.
    let mut written = 0;
    for chunk in flood.chunks(64 * 1024) {
        let wrote = tokio::time::timeout(
            Duration::from_secs(2),
            tokio::io::AsyncWriteExt::write_all(&mut stream, chunk),
        )
        .await;
        if wrote.is_err() {
            break;
        }
        written += chunk.len();
    }
    assert!(
        written < 4 * 1024 * 1024,
        "the server read {written} bytes of requests it could not answer"
    );
    drop(stream);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_server_with_another_data_directory_leaves_a_live_socket_alone() {
    let server = Running::start().await;
    let other = tempfile::tempdir().unwrap();
    let runtime = server
        .paths
        .dir(botd_config::Dir::Runtime)
        .parent()
        .unwrap()
        .to_owned();
    let root = other.path().to_owned();
    let paths = XdgPaths::resolve(&root, |name| {
        if name == "XDG_RUNTIME_DIR" {
            return Some(runtime.clone().into_os_string());
        }
        name.strip_prefix("XDG_")
            .map(|n| root.join(n.to_lowercase()).into_os_string())
    })
    .unwrap();
    assert_eq!(
        paths.path(Location::Socket),
        server.paths.path(Location::Socket)
    );
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &["store.durability=normal".to_owned()],
        key_names: None,
    })
    .unwrap()
    .config;
    let second = Server::start(&paths, &config, |_| Vec::new()).await;
    assert!(
        matches!(second, Err(botd_server::ServeError::SocketInUse { .. })),
        "{:?}",
        second.as_ref().err()
    );
    // The first server still answers.
    let mut stream = server.connect().await;
    send(&mut stream, &request(1, RequestBody::DescribeServer)).await;
    assert!(matches!(recv(&mut stream).await, ServerFrame::Response(_)));
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_root_must_be_absolute() {
    let server = Running::start().await;
    let mut stream = server.connect().await;
    let create = RequestBody::ProjectCommand {
        project: PROJECT,
        command_id: command(1),
        command: ProjectCommand::Create {
            title: "demo".to_owned(),
            root: "demo".to_owned(),
        },
    };
    send(&mut stream, &request(1, create)).await;
    match recv(&mut stream).await {
        ServerFrame::Error(e) => {
            assert_eq!((e.id, e.code), (Some(CallId(1)), ErrorCode::Malformed));
        }
        other => panic!("{other:?}"),
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn memory_is_curated_through_the_server_as_the_bot() {
    use botd_domain::{BotName, MemoryAnswer, MemoryCall, MemoryPage, MemoryQuery, Mind};
    use botd_engine::fake_memory::FakeMemoryServer;

    let running = Running::start().await;
    let curate = |id, call| {
        request(
            id,
            RequestBody::CurateMemory {
                bot: BotName::new("scout").unwrap(),
                mind: Mind::Bot,
                call,
            },
        )
    };
    let mut stream = running.connect().await;

    // By default `memory.server` names the memory socket in the
    // runtime directory. Nothing listens there yet.
    send(&mut stream, &curate(1, MemoryCall::Export)).await;
    match recv(&mut stream).await {
        ServerFrame::Error(e) => {
            assert_eq!(e.id, Some(CallId(1)));
            assert_eq!(e.code, ErrorCode::MemoryUnavailable);
        }
        other => panic!("{other:?}"),
    }

    let socket = running.paths.path(Location::MemorySocket);
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let fake = FakeMemoryServer::start(&socket, &["list", "pin"]);
    let seed = fake.insert(
        "scout",
        "fact",
        "Owen keeps the seed list in the shared drive.",
    );

    send(
        &mut stream,
        &curate(2, MemoryCall::List(MemoryQuery::default())),
    )
    .await;
    match recv(&mut stream).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Memory {
                answer: MemoryAnswer::Page(MemoryPage { memories, .. }),
            } => assert_eq!(memories, std::slice::from_ref(&seed)),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }

    send(&mut stream, &curate(3, MemoryCall::Pin { id: seed.id })).await;
    match recv(&mut stream).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Memory {
                answer: MemoryAnswer::Memory { memory },
            } => assert!(memory.pinned),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    assert!(fake.memories("scout")[0].pinned);

    send(&mut stream, &curate(4, MemoryCall::Forget { id: seed.id })).await;
    match recv(&mut stream).await {
        ServerFrame::Error(e) => assert_eq!(e.code, ErrorCode::Unsupported),
        other => panic!("{other:?}"),
    }
    assert_eq!(fake.memories("scout").len(), 1);
    assert!(fake.agents().contains(&"scout".to_owned()));
    running.stop().await;
}

/// With no `store.database` the server runs a PostgreSQL of its own on a
/// socket in its runtime directory, and stops it with the server.
#[tokio::test(flavor = "multi_thread")]
async fn the_default_database_is_a_postgres_the_server_runs_and_stops() {
    if !botd_engine::testing::require_postgres() {
        return;
    }
    let server = Running::start_on(None).await;
    let data = server.paths.path(Location::Database);
    assert!(
        data.join("PG_VERSION").is_file(),
        "no cluster in {}",
        data.display()
    );
    let postgres = server
        .paths
        .dir(botd_config::Dir::Runtime)
        .join(".s.PGSQL.5432");
    assert!(postgres.exists(), "no PostgreSQL socket");

    let mut stream = server.connect().await;
    let create = RequestBody::ProjectCommand {
        project: PROJECT,
        command_id: command(1),
        command: ProjectCommand::Create {
            title: "managed".to_owned(),
            root: "/src/managed".to_owned(),
        },
    };
    send(&mut stream, &request(1, create)).await;
    assert!(matches!(recv(&mut stream).await, ServerFrame::Response(_)));
    drop(stream);

    server.stop().await;
    assert!(
        std::os::unix::net::UnixStream::connect(&postgres).is_err(),
        "PostgreSQL still answers after the server stopped"
    );
}

/// A PostgreSQL that cannot be found is an error that names the setting
/// that points at one, and the server leaves nothing running.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_cannot_find_postgresql_names_the_setting() {
    if !botd_engine::testing::require_postgres() {
        return;
    }
    let empty = tempfile::tempdir().unwrap();
    let flag = format!("store.postgres_bin={}", empty.path().display());
    let (_dir, paths, config) = setup(None, &[flag]);
    let error = Server::start(&paths, &config, |_| Vec::new())
        .await
        .err()
        .expect("no PostgreSQL in an empty directory");
    assert!(
        matches!(error, botd_server::ServeError::Database(_)),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(text.contains("store.postgres_bin"), "{text}");
    assert!(
        std::error::Error::source(&error).is_some(),
        "the cause is kept, not turned into text"
    );
}

/// Whatever fails after the PostgreSQL started stops it again: here the
/// socket cannot be bound because a directory is in its place.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_fails_to_start_stops_the_postgres_it_started() {
    if !botd_engine::testing::require_postgres() {
        return;
    }
    let (_dir, paths, config) = setup(None, &[]);
    std::fs::create_dir_all(paths.path(Location::Socket)).unwrap();
    let error = Server::start(&paths, &config, |_| Vec::new())
        .await
        .err()
        .expect("the socket cannot be bound");
    assert!(
        matches!(error, botd_server::ServeError::Io { .. }),
        "{error:?}"
    );
    let postgres = paths.dir(botd_config::Dir::Runtime).join(".s.PGSQL.5432");
    assert!(
        std::os::unix::net::UnixStream::connect(&postgres).is_err(),
        "PostgreSQL still answers after the server failed to start"
    );
}

/// `store.inline_limit` is a live key: a reload applies it to the steps
/// written after it. A refused command's step holds the command, so it is
/// a body of a known size without a provider.
#[tokio::test(flavor = "multi_thread")]
async fn a_reloaded_inline_limit_applies_to_the_next_step() {
    let db = TestDatabase::new();
    let (_dir, paths, config) = setup(Some(&db), &[]);
    let (_other, _, smaller) = setup(Some(&db), &["store.inline_limit=0B".to_owned()]);
    let server = Server::start(&paths, &config, |_| Vec::new())
        .await
        .unwrap();
    let live = server.live_keys();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    let running = Running {
        _dir: tempfile::tempdir().unwrap(),
        db: None,
        paths,
        stop: Some(stop),
        task: Some(task),
        live: live.clone(),
    };
    let mut client = running.connect().await;
    // The thread does not exist, so the domain refuses, and the refusal's
    // step holds the command.
    let refuse = async |client: &mut UnixStream, n: u8| {
        let thread = botd_domain::ThreadId::from_u128(0x7000 + u128::from(n));
        let rename = botd_domain::ThreadCommand::Rename {
            title: "x".to_owned(),
        };
        send(
            client,
            &request(
                u64::from(n),
                RequestBody::ThreadCommand {
                    thread,
                    command_id: command(u128::from(n)),
                    command: rename,
                },
            ),
        )
        .await;
        assert!(matches!(
            recv(client).await,
            ServerFrame::Response(r) if matches!(r.body, ResponseBody::Outcome(CommandOutcome::Rejected { .. }))
        ));
    };
    let attached = || {
        db.session().scalar(
            "SELECT count(*) FROM steps WHERE kind = 'command.refused' AND body_attachment IS NOT NULL",
        )
    };

    refuse(&mut client, 1).await;
    assert_eq!(attached(), "0", "under the default limit the body stays");
    live.apply(&smaller).await;
    refuse(&mut client, 2).await;
    assert_eq!(attached(), "1", "the new limit applies to the next step");
    running.stop().await;
}

/// Takes the shell subscription and returns its snapshot.
async fn shell_snapshot(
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
    let (mut subscribed, mut snapshot) = (false, None);
    while !subscribed || snapshot.is_none() {
        match recv(client).await {
            ServerFrame::Response(_) => subscribed = true,
            ServerFrame::Snapshot(s) => match s.body {
                SnapshotBody::Shell(shell) => snapshot = Some(shell),
                other @ SnapshotBody::Thread(_) => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }
    snapshot.unwrap()
}

/// The first start writes chief, which the shell lists with the standing
/// thread the bot talks in. A restart finds the same bot and thread, and
/// writes nothing again.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_start_writes_chief_and_a_restart_keeps_its_standing_thread() {
    let running = Running::start_with_provider().await;
    let config = running.paths.dir(botd_config::Dir::Config).to_owned();
    assert!(config.join("bots/chief.toml").is_file());
    assert!(config.join("bots/chief.soul.md").is_file());

    let mut client = running.connect().await;
    let shell = shell_snapshot(&mut client, 1).await;
    let [chief] = shell.bots.as_slice() else {
        panic!("one bot: {:?}", shell.bots)
    };
    assert_eq!(chief.name, "chief");
    let thread = chief.standing_thread.expect("a standing thread");
    let summary = shell.thread(thread).expect("the thread is in the shell");
    assert_eq!(summary.bot, Some(chief.id));
    assert_eq!(shell.bot_of(thread).map(|b| b.name.as_str()), Some("chief"));
    drop(client);

    // Edits to the files survive a restart, and nothing is written over them.
    std::fs::write(config.join("bots/chief.soul.md"), "my own soul\n").unwrap();
    let running = running.restart().await;
    assert_eq!(
        std::fs::read_to_string(config.join("bots/chief.soul.md")).unwrap(),
        "my own soul\n"
    );
    let mut client = running.connect().await;
    let again = shell_snapshot(&mut client, 1).await;
    assert_eq!(again.bots, shell.bots, "the same bot, in the same thread");
    assert_eq!(
        again.threads.iter().filter(|t| t.bot.is_some()).count(),
        1,
        "no second standing thread"
    );
    running.stop().await;
}

/// A bot file added or removed while the server runs changes the shell, and
/// a file that cannot be used leaves its bot as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_bot_file_changed_while_the_server_runs_changes_the_shell() {
    let running = Running::start_with_provider().await;
    let bots = running.paths.path(Location::Bots);
    let mut client = running.connect().await;
    let shell = shell_snapshot(&mut client, 1).await;
    assert_eq!(shell.bots.len(), 1);

    let next = async |client: &mut UnixStream, want: fn(&ShellChange) -> bool| loop {
        if let ServerFrame::Event(event) = recv(client).await {
            let botd_protocol::EventBody::Shell(shell) = event.body else {
                continue;
            };
            if let Some(change) = shell.changes.into_iter().find(want) {
                return change;
            }
        }
    };

    std::fs::write(bots.join("scout.toml"), "instructions = \"Look around.\"\n").unwrap();
    let ShellChange::BotUpserted { bot } = next(
        &mut client,
        |c| matches!(c, ShellChange::BotUpserted { bot } if bot.name == "scout"),
    )
    .await
    else {
        unreachable!()
    };
    assert_eq!(bot.name, "scout");

    // A typo leaves the bot as it was; fixing it applies from then on.
    std::fs::write(bots.join("scout.toml"), "instructions = \n").unwrap();
    std::fs::remove_file(bots.join("chief.toml")).unwrap();
    let ShellChange::BotRemoved { bot: removed } =
        next(&mut client, |c| matches!(c, ShellChange::BotRemoved { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(shell.bots[0].id, removed, "chief went with its file");
    let mut late = running.connect().await;
    let names: Vec<_> = shell_snapshot(&mut late, 1)
        .await
        .bots
        .into_iter()
        .map(|b| b.name)
        .collect();
    assert_eq!(names, ["scout"], "scout stayed with its typo");
    running.stop().await;
}

/// The shell as the server has it once `check` holds of it, read again
/// until it does.
async fn shell_where(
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
async fn describe(running: &Running) -> botd_protocol::ServerInfo {
    let mut client = running.connect().await;
    send(&mut client, &request(1, RequestBody::DescribeServer)).await;
    match recv(&mut client).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Server(info) => info,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// A bot whose file says no model takes the configuration's, and a
/// configuration loaded again changes it for the bot and for the answer of
/// `describe_server`, with no change to a file.
#[tokio::test(flavor = "multi_thread")]
async fn a_reloaded_default_model_reaches_the_bots_that_take_it() {
    let running = Running::start_with_provider().await;
    let (_other, _, reloaded) = setup(
        running.database(),
        &[
            "threads.default_model=fake/another".to_owned(),
            "threads.permission_mode=full_access".to_owned(),
            "bots.default=scout".to_owned(),
        ],
    );
    let shell = shell_where(&running, |s| {
        s.bots
            .first()
            .and_then(|b| b.standing_thread)
            .is_some_and(|t| s.thread(t).is_some())
    })
    .await;
    let thread = shell.bots[0].standing_thread.unwrap();
    assert_eq!(shell.thread(thread).unwrap().model.model.0, "default");
    let before = describe(&running).await;
    assert_eq!(before.defaults.model.model.0, "default");
    assert_eq!(before.default_bot.as_deref(), Some("chief"));

    running.live.apply(&reloaded).await;

    let after = shell_where(&running, |s| {
        s.thread(thread)
            .is_some_and(|t| t.model.model.0 == "another")
    })
    .await;
    assert_eq!(
        after.thread(thread).unwrap().permission_mode,
        botd_domain::PermissionMode::FullAccess
    );
    let info = describe(&running).await;
    assert_eq!(info.defaults.model.model.0, "another");
    assert_eq!(info.default_bot.as_deref(), Some("scout"));
    running.stop().await;
}

/// A `bots/` directory that cannot be listed says nothing of the bots, so no
/// bot is removed for it, and the bots come back to what the files say once
/// it can.
#[tokio::test(flavor = "multi_thread")]
async fn a_bots_directory_that_cannot_be_listed_removes_no_bot() {
    let running = Running::start_with_provider().await;
    let bots = running.paths.path(Location::Bots);
    let chief = std::fs::read_to_string(bots.join("chief.toml")).unwrap();
    let soul = std::fs::read_to_string(bots.join("chief.soul.md")).unwrap();
    let shell = shell_where(&running, |s| s.bots.len() == 1).await;

    // A file where the directory was lists as nothing and as nothing else:
    // the failure holds when the tests run as a user that reads anything.
    std::fs::remove_dir_all(&bots).unwrap();
    std::fs::write(&bots, "not a directory").unwrap();
    // The watch looks every couple of seconds; give it two looks.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(shell_where(&running, |_| true).await.bots, shell.bots);

    // Back, with another bot too: the files are the truth again.
    std::fs::remove_file(&bots).unwrap();
    std::fs::create_dir(&bots).unwrap();
    std::fs::write(bots.join("chief.toml"), chief).unwrap();
    std::fs::write(bots.join("chief.soul.md"), soul).unwrap();
    std::fs::write(bots.join("scout.toml"), "instructions = \"Look.\"\n").unwrap();
    let after = shell_where(&running, |s| s.bots.len() == 2).await;
    assert!(
        after.bots.iter().any(|b| b.id == shell.bots[0].id),
        "chief is the bot it was"
    );
    running.stop().await;
}

/// What the server answers the activity requests of the operator, which
/// the connecting test is: the events its commands made, a statement, the
/// refusals with their own codes, and a prune.
#[tokio::test(flavor = "multi_thread")]
async fn the_operator_reads_and_prunes_the_activity_log() {
    let server = Running::start().await;
    let mut stream = server.connect().await;
    let create = RequestBody::ProjectCommand {
        project: PROJECT,
        command_id: command(1),
        command: ProjectCommand::Create {
            title: "demo".to_owned(),
            root: "/srv/demo".to_owned(),
        },
    };
    send(&mut stream, &request(1, create)).await;
    assert!(matches!(recv(&mut stream).await, ServerFrame::Response(_)));

    let ask = |id, query| request(id, RequestBody::QueryActivity { query });
    let filter = ActivityQuery::Filter(Box::new(ActivityFilter {
        kind: vec!["event.*".to_owned()],
        ..ActivityFilter::default()
    }));
    send(&mut stream, &ask(2, filter)).await;
    let ServerFrame::Response(r) = recv(&mut stream).await else {
        panic!("a response");
    };
    let ResponseBody::Activity {
        answer: ActivityAnswer::Rows { rows, next },
    } = r.body
    else {
        panic!("rows, not {:?}", r.body);
    };
    assert_eq!(next, None);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].kind.starts_with("event."), "{:?}", rows[0]);

    let sql = |statement: &str| ActivityQuery::Sql {
        statement: statement.to_owned(),
        limit: None,
    };
    send(&mut stream, &ask(3, sql("select 1 as one"))).await;
    let ServerFrame::Response(r) = recv(&mut stream).await else {
        panic!("a response");
    };
    assert_eq!(
        r.body,
        ResponseBody::Activity {
            answer: ActivityAnswer::Sql {
                columns: vec!["one".to_owned()],
                rows: vec![vec![serde_json::json!(1)]],
                truncated: false,
            }
        }
    );

    for (id, query, code) in [
        (4, sql("delete from steps"), ErrorCode::NotReadOnly),
        (
            5,
            ActivityQuery::Show {
                id: "xyz".to_owned(),
            },
            ErrorCode::InvalidQuery,
        ),
    ] {
        send(&mut stream, &ask(id, query)).await;
        match recv(&mut stream).await {
            ServerFrame::Error(e) => assert_eq!((e.id, e.code), (Some(CallId(id)), code), "{e:?}"),
            other => panic!("{other:?}"),
        }
    }

    let prune = |before: &str| {
        request(
            7,
            RequestBody::PruneActivity {
                before: before.parse().unwrap(),
            },
        )
    };
    send(&mut stream, &prune("2020-01-01")).await;
    let ServerFrame::Response(r) = recv(&mut stream).await else {
        panic!("a response");
    };
    assert_eq!(r.body, ResponseBody::Pruned { steps: 0 });
    // A time that is none never reaches the log: the frame does not decode.
    let raw = br#"{"type":"request","id":8,"body":{"method":"prune_activity","before":"lately"}}"#;
    let mut frame = u32::try_from(raw.len()).unwrap().to_be_bytes().to_vec();
    frame.extend_from_slice(raw);
    tokio::io::AsyncWriteExt::write_all(&mut stream, &frame)
        .await
        .unwrap();
    match recv(&mut stream).await {
        ServerFrame::Error(e) => {
            assert_eq!(
                (e.id, e.code),
                (Some(CallId(8)), ErrorCode::Malformed),
                "{e:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    server.stop().await;
}

/// One request on its own connection, answered.
async fn ask(running: &Running, body: RequestBody) -> ServerFrame {
    let mut client = running.connect().await;
    send(&mut client, &request(1, body)).await;
    recv(&mut client).await
}

fn submit(n: u128, bot: Option<&str>, prompt: &str) -> RequestBody {
    submit_as(command(n), bot, prompt, None)
}

fn submit_as(
    command_id: CommandId,
    bot: Option<&str>,
    prompt: &str,
    project: Option<botd_protocol::ProjectSelector>,
) -> RequestBody {
    RequestBody::SubmitTask {
        command_id,
        prompt: prompt.to_owned(),
        bot: bot.map(|b| botd_domain::BotName::new(b).unwrap()),
        project,
        title: None,
    }
}

fn error_code(frame: &ServerFrame) -> ErrorCode {
    match frame {
        ServerFrame::Error(e) => e.code,
        other => panic!("not an error: {other:?}"),
    }
}

fn submitted(frame: ServerFrame) -> (botd_domain::TaskId, botd_domain::BotId) {
    match frame {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::TaskSubmitted { task, bot } => (task, bot),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// A task handed to the default bot shows in the shell and reads back in
/// full, a retry under the same id files no second, and cancelling it ends
/// it.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_filed_listed_read_and_cancelled_over_the_wire() {
    let running = Running::start_with_provider().await;
    let mut client = running.connect().await;
    let shell = shell_snapshot(&mut client, 1).await;
    assert_eq!(shell.tasks.len(), 0);
    let chief = shell.bots[0].id;

    // No bot named: the default bot, chief, takes it.
    send(
        &mut client,
        &request(2, submit(1, None, "Add a flag.\n\nTo bot bots.")),
    )
    .await;
    let (task, bot) = loop {
        match recv(&mut client).await {
            ServerFrame::Response(r) if r.id == CallId(2) => {
                break submitted(ServerFrame::Response(r));
            }
            ServerFrame::Event(_) => {}
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(bot, chief);
    assert_eq!(
        submitted(ask(&running, submit(1, None, "Add a flag.\n\nTo bot bots.")).await),
        (task, bot)
    );

    let shell = shell_where(&running, |s| s.task(task).is_some()).await;
    assert_eq!(shell.tasks.len(), 1, "a retry files nothing more");
    let listed = shell.task(task).unwrap();
    assert_eq!(listed.title, "Add a flag.");
    assert_eq!(listed.bot, chief);
    assert!(listed.parent.is_none() && listed.project.is_none() && listed.doing.is_none());

    let detail = match ask(&running, RequestBody::ReadTask { task }).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Task { task } => task,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(detail.brief, "Add a flag.\n\nTo bot bots.");
    assert!(detail.journal.is_empty() && detail.outcome.is_none() && detail.subtasks.is_empty());

    // Cancelled, it ends in the shell and in its detail.
    let cancel = RequestBody::BotCommand {
        bot,
        command_id: command(2),
        command: botd_domain::BotCommand::CancelTask { task },
    };
    match ask(&running, cancel).await {
        ServerFrame::Response(r) => assert!(
            matches!(
                r.body,
                ResponseBody::Outcome(CommandOutcome::Accepted { events: 1, .. })
            ),
            "{r:?}"
        ),
        other => panic!("{other:?}"),
    }
    let shell = shell_where(&running, |s| {
        s.task(task)
            .is_some_and(|t| t.phase == botd_domain::TaskPhase::Cancelled)
    })
    .await;
    assert_eq!(shell.tasks.len(), 1);
    match ask(&running, RequestBody::ReadTask { task }).await {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Task { task } => {
                assert_eq!(task.outcome, Some(botd_protocol::TaskResult::Cancelled));
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
    running.stop().await;
}

/// Each way a task request fails has the code the page gives it.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_request_that_cannot_be_filed_fails_with_the_code_the_page_names() {
    let running = Running::start_with_provider().await;
    let known = submitted(ask(&running, submit(1, Some("chief"), "Real work.")).await).0;

    let nobody = ask(&running, submit(2, Some("nobody"), "Work.")).await;
    assert_eq!(error_code(&nobody), ErrorCode::NoSuchBot);
    match nobody {
        ServerFrame::Error(e) => assert!(e.message.contains("chief"), "{}", e.message),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        error_code(&ask(&running, submit(3, Some("chief"), "   ")).await),
        ErrorCode::Malformed
    );
    // An id another stream used is taken. The same id on the bot's own
    // stream is a retry, and answers the task it filed.
    let made = RequestBody::ProjectCommand {
        project: PROJECT,
        command_id: command(6),
        command: ProjectCommand::Create {
            title: "p".to_owned(),
            root: "/tmp".to_owned(),
        },
    };
    assert!(matches!(
        ask(&running, made).await,
        ServerFrame::Response(_)
    ));
    assert_eq!(
        error_code(&ask(&running, submit(6, Some("chief"), "Work.")).await),
        ErrorCode::CommandIdTaken
    );
    assert_eq!(
        submitted(ask(&running, submit(1, Some("chief"), "Different work.")).await).0,
        known
    );
    let project = |selector| submit_as(command(4), Some("chief"), "Work.", Some(selector));
    for selector in [
        botd_protocol::ProjectSelector::Name {
            name: "nonesuch".to_owned(),
        },
        botd_protocol::ProjectSelector::Path {
            path: "/no/such/folder".to_owned(),
        },
        botd_protocol::ProjectSelector::Path {
            path: "relative".to_owned(),
        },
    ] {
        assert_eq!(
            error_code(&ask(&running, project(selector)).await),
            ErrorCode::ProjectNotFound
        );
    }
    let unknown = RequestBody::ReadTask {
        task: botd_domain::TaskId::from_u128(0x77),
    };
    assert_eq!(
        error_code(&ask(&running, unknown).await),
        ErrorCode::NoSuchTask
    );
    let strange_bot = RequestBody::BotCommand {
        bot: botd_domain::BotId::from_u128(0x77),
        command_id: command(9),
        command: botd_domain::BotCommand::CancelTask {
            task: botd_domain::TaskId::from_u128(0x77),
        },
    };
    assert_eq!(
        error_code(&ask(&running, strange_bot).await),
        ErrorCode::NoSuchBot
    );
    // The engine's own ids are not a client's.
    let reserved = submit_as(
        CommandId::from_u128(0x0000_0000_0000_5000_8000_0000_0000_0001),
        Some("chief"),
        "Work.",
        None,
    );
    assert_eq!(
        error_code(&ask(&running, reserved).await),
        ErrorCode::ReservedCommandId
    );
    running.stop().await;
}

/// With no default bot, a request that names none says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_names_no_bot_needs_a_default_bot() {
    let running = Running::start_with_flags(&["bots.default=".to_owned()]).await;
    assert_eq!(
        error_code(&ask(&running, submit(1, None, "Work.")).await),
        ErrorCode::NoDefaultBot
    );
    // Naming one still works.
    submitted(ask(&running, submit(1, Some("chief"), "Work.")).await);
    running.stop().await;
}

// The agent tool endpoint, as a bot's threads call it.

/// A session the held fake was opened for: the thread, the endpoint it was
/// given and its token.
struct Granted {
    thread: botd_domain::ThreadId,
    url: String,
    token: String,
}

/// What an HTTP request to the endpoint came back with.
struct Http {
    status: u16,
    body: String,
}

impl Running {
    /// The sessions the held fake opened with the endpoint, once there are
    /// `count` of them.
    async fn granted(&self, count: usize) -> Vec<Granted> {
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
async fn http(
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
async fn rpc(who: &Granted, message: &serde_json::Value) -> (u16, serde_json::Value) {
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
async fn tool(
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
async fn tool_names(who: &Granted) -> Vec<String> {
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
async fn held_task(running: &Running) -> (botd_domain::TaskId, Granted) {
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
async fn start_worker(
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

/// The endpoint refuses what it should before it reads a message, and
/// answers each message as the page says.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_endpoint_checks_the_token_the_request_and_the_message() {
    let running = Running::start_with_held_sessions().await;
    let (_, bot) = held_task(&running).await;
    let (url, token) = (bot.url.as_str(), Some(bot.token.as_str()));
    assert!(
        url.starts_with("http://127.0.0.1:") && url.ends_with("/mcp"),
        "{url}"
    );

    let body = br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    let post = |token, path| http(url, token, "POST", path, body.len(), body);
    // The token comes first, whatever else is wrong.
    assert_eq!(post(None, "/mcp").await.status, 401);
    assert_eq!(post(Some("not-a-token"), "/mcp").await.status, 401);
    assert_eq!(post(None, "/elsewhere").await.status, 401);
    assert_eq!(post(token, "/elsewhere").await.status, 404);
    assert_eq!(http(url, token, "GET", "/mcp", 0, b"").await.status, 405);
    assert_eq!(
        http(url, token, "POST", "/mcp", 1024 * 1024 + 1, b"")
            .await
            .status,
        413
    );
    assert_eq!(post(token, "/mcp").await.status, 200);

    let who = &bot;
    let message = |m: serde_json::Value| async move { rpc(who, &m).await };
    let (status, answer) = message(serde_json::json!({
        "jsonrpc": "2.0", "id": "a", "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}},
    }))
    .await;
    assert_eq!(status, 200);
    assert_eq!(answer["id"], "a");
    assert_eq!(answer["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(answer["result"]["serverInfo"]["name"], "botd");
    assert!(answer["result"]["capabilities"]["tools"].is_object());

    // A notification, and a response, answer 202 and run nothing.
    let notified = serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(message(notified).await, (202, serde_json::Value::Null));
    let unasked = serde_json::json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "start_worker"}});
    assert_eq!(message(unasked).await.0, 202);
    let responded = serde_json::json!({"jsonrpc": "2.0", "id": 3, "result": {}});
    assert_eq!(message(responded).await.0, 202);

    let (status, answer) =
        message(serde_json::json!({"jsonrpc": "2.0", "id": 4, "method": "ping"})).await;
    assert_eq!((status, &answer["result"]), (200, &serde_json::json!({})));
    let (status, answer) =
        message(serde_json::json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"})).await;
    assert_eq!(
        (status, &answer["error"]["code"]),
        (200, &serde_json::json!(-32601))
    );
    let (status, answer) = message(serde_json::json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "rm_rf"}})).await;
    assert_eq!(
        (status, &answer["error"]["code"]),
        (200, &serde_json::json!(-32602))
    );

    let bad = |body: &'static str| async move {
        let answer = http(url, token, "POST", "/mcp", body.len(), body.as_bytes()).await;
        let message: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
        (answer.status, message["error"]["code"].as_i64().unwrap())
    };
    assert_eq!(bad("not json").await, (400, -32700));
    assert_eq!(
        bad(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#).await,
        (400, -32600)
    );
    assert_eq!(bad(r#"{"id":1,"method":"ping"}"#).await, (400, -32600));
    assert_eq!(
        bad(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#).await,
        (400, -32600)
    );
    running.stop().await;
}

/// A bot reports on its task and starts a worker through its tools, and
/// a call that is not well formed is refused with the argument named.
#[tokio::test(flavor = "multi_thread")]
async fn a_bot_reports_on_its_task_and_starts_a_worker_through_its_tools() {
    let running = Running::start_with_held_sessions().await;
    let (task, bot) = held_task(&running).await;
    assert_eq!(
        tool_names(&bot).await,
        [
            "start_worker",
            "message_thread",
            "raise_decision",
            "withdraw_decision",
            "create_subtask",
            "report_task",
            "file_capture"
        ]
    );

    let (refused, said) = tool(
        &bot,
        "report_task",
        serde_json::json!({"task": task, "report": "status", "text": "Reading the code."}),
    )
    .await;
    assert_eq!(
        (refused, said),
        (false, serde_json::json!({"phase": "working"}))
    );
    shell_where(&running, |s| {
        s.task(task)
            .is_some_and(|t| t.doing.as_deref() == Some("Reading the code."))
    })
    .await;

    let worker = start_worker(&bot, task, "Edit the parser.\n\nKeep it small.").await;
    let shell = shell_where(&running, |s| s.threads.iter().any(|t| t.id == worker)).await;
    let listed = shell.threads.iter().find(|t| t.id == worker).unwrap();
    assert_eq!((listed.task, listed.parent), (Some(task), Some(bot.thread)));
    assert_eq!(listed.title, "Edit the parser.");

    // A call whose arguments do not fit says why, and what the tool takes.
    for (arguments, named) in [
        (serde_json::json!({}), "missing field `prompt`"),
        (serde_json::json!({"prompt": 4}), "invalid type"),
        (serde_json::json!({"prompt": "x", "task": "nope"}), "`task`"),
        (
            serde_json::json!({"prompt": "x", "task": task, "permission_mode": "root"}),
            "unknown variant `root`",
        ),
    ] {
        let (refused, said) = tool(&bot, "start_worker", arguments).await;
        let said = said.as_str().unwrap();
        assert!(refused && said.contains(named), "{said}");
        assert!(said.contains("`prompt` (required)"), "{said}");
    }
    running.stop().await;
}

/// A worker's session has the endpoint too, with the tools a worker may call.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_has_the_tools_a_worker_may_call() {
    let running = Running::start_with_held_sessions().await;
    let (task, bot) = held_task(&running).await;
    let worker = start_worker(&bot, task, "Edit the parser.").await;

    let session = running.granted(2).await.remove(1);
    assert_eq!(session.thread, worker);
    assert_eq!(
        tool_names(&session).await,
        [
            "start_worker",
            "message_thread",
            "raise_decision",
            "withdraw_decision"
        ]
    );
    let (refused, said) = tool(
        &session,
        "create_subtask",
        serde_json::json!({"parent": task, "title": "Part", "brief": "A part."}),
    )
    .await;
    assert!(
        refused && said.as_str().unwrap().contains("Only the bot's own thread"),
        "{said}"
    );
    let (refused, said) = tool(
        &session,
        "message_thread",
        serde_json::json!({"thread": bot.thread, "text": "Parser edited."}),
    )
    .await;
    assert_eq!(
        (refused, said),
        (false, serde_json::json!({"queued": true}))
    );
    running.stop().await;
}

/// A subtask holds its parent open and the refusal says which, and failing
/// the parent ends the subtask and leaves its worker nothing to start.
#[tokio::test(flavor = "multi_thread")]
async fn a_subtask_holds_its_parent_open_and_failing_the_parent_ends_both() {
    let running = Running::start_with_held_sessions().await;
    let (task, bot) = held_task(&running).await;
    start_worker(&bot, task, "Edit the parser.").await;
    let worker = running.granted(2).await.remove(1);

    let (refused, said) = tool(
        &bot,
        "create_subtask",
        serde_json::json!({"parent": task, "title": "Part", "brief": "A part."}),
    )
    .await;
    assert!(!refused, "{said}");
    let subtask: botd_domain::TaskId = said["task"].as_str().unwrap().parse().unwrap();
    let shell = shell_where(&running, |s| s.task(subtask).is_some()).await;
    assert_eq!(shell.task(subtask).unwrap().parent, Some(task));
    let (refused, said) = tool(
        &bot,
        "report_task",
        serde_json::json!({"task": task, "report": "done", "text": "Done."}),
    )
    .await;
    assert!(
        refused && said.as_str().unwrap().contains(&subtask.to_string()),
        "{said}"
    );

    let (refused, said) = tool(
        &bot,
        "report_task",
        serde_json::json!({"task": task, "report": "failed", "text": "Cannot be done."}),
    )
    .await;
    assert_eq!(
        (refused, said),
        (false, serde_json::json!({"phase": "failed"}))
    );
    shell_where(&running, |s| {
        s.task(subtask)
            .is_some_and(|t| t.phase == botd_domain::TaskPhase::Cancelled)
    })
    .await;
    // The worker's session is open until it idles out, and its tools can no
    // longer start work for a task that has ended.
    let (refused, said) = tool(
        &worker,
        "start_worker",
        serde_json::json!({"prompt": "More work."}),
    )
    .await;
    assert!(refused, "{said}");
    running.stop().await;
}

fn capture(n: u128, bot: Option<&str>, text: &str) -> RequestBody {
    RequestBody::Capture {
        command_id: command(n),
        text: text.to_owned(),
        bot: bot.map(|b| botd_domain::BotName::new(b).unwrap()),
        project: None,
    }
}

fn stored(frame: ServerFrame) -> (botd_domain::InboxId, botd_domain::BotId) {
    match frame {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::CaptureStored { capture, bot } => (capture, bot),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

fn outcome(frame: ServerFrame) -> CommandOutcome {
    match frame {
        ServerFrame::Response(r) => match r.body {
            ResponseBody::Outcome(outcome) => outcome,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

/// A thought handed to the default bot is stored once however often it is
/// sent, and the bot files it as a task through its tool.
#[tokio::test(flavor = "multi_thread")]
async fn a_thought_is_stored_over_the_wire_and_filed_by_the_bot() {
    let running = Running::start_with_held_sessions().await;
    let (_, bot) = held_task(&running).await;
    let chief = shell_where(&running, |s| !s.bots.is_empty()).await.bots[0].id;

    let (capture_id, taker) = stored(ask(&running, capture(20, None, "Water the plants.")).await);
    assert_eq!(taker, chief, "no bot named: the default bot took it");
    assert_eq!(
        stored(ask(&running, capture(20, Some("chief"), "Water the plants.")).await),
        (capture_id, chief),
        "the same id is the same thought"
    );

    let (refused, said) = tool(
        &bot,
        "file_capture",
        serde_json::json!({"capture": capture_id, "filing": "task"}),
    )
    .await;
    assert!(!refused, "{said}");
    let filed: botd_domain::TaskId = said["task"].as_str().unwrap().parse().unwrap();
    let shell = shell_where(&running, |s| s.task(filed).is_some()).await;
    assert_eq!(shell.task(filed).unwrap().title, "Water the plants.");
    running.stop().await;
}

/// Each way a capture fails has the code the page gives it.
#[tokio::test(flavor = "multi_thread")]
async fn a_thought_that_cannot_be_stored_fails_with_the_code_the_page_names() {
    let running = Running::start_with_provider().await;
    assert_eq!(
        error_code(&ask(&running, capture(21, Some("nobody"), "Thought.")).await),
        ErrorCode::NoSuchBot
    );
    let empty = ask(&running, capture(22, Some("chief"), "  \n ")).await;
    assert_eq!(error_code(&empty), ErrorCode::Malformed);
    match empty {
        ServerFrame::Error(e) => {
            assert!(e.message.contains("the thought is empty"), "{}", e.message);
        }
        other => panic!("{other:?}"),
    }
    let long = "x".repeat(20_001);
    assert_eq!(
        error_code(&ask(&running, capture(23, Some("chief"), &long)).await),
        ErrorCode::Malformed
    );
    let elsewhere = RequestBody::Capture {
        command_id: command(24),
        text: "Thought.".to_owned(),
        bot: None,
        project: Some(botd_protocol::ProjectSelector::Name {
            name: "nonesuch".to_owned(),
        }),
    };
    assert_eq!(
        error_code(&ask(&running, elsewhere).await),
        ErrorCode::ProjectNotFound
    );
    let reserved = capture_as(
        CommandId::from_u128(0x0000_0000_0000_5000_8000_0000_0000_0001),
        "Thought.",
    );
    assert_eq!(
        error_code(&ask(&running, reserved).await),
        ErrorCode::ReservedCommandId
    );
    running.stop().await;

    let running = Running::start_with_flags(&["bots.default=".to_owned()]).await;
    assert_eq!(
        error_code(&ask(&running, capture(25, None, "Thought.")).await),
        ErrorCode::NoDefaultBot
    );
    running.stop().await;
}

fn capture_as(command_id: CommandId, text: &str) -> RequestBody {
    RequestBody::Capture {
        command_id,
        text: text.to_owned(),
        bot: None,
        project: None,
    }
}

/// A question an agent raised is in the shell's queue and on its task, an
/// answer closes it, and the answer's refusals are the ones the page names.
#[tokio::test(flavor = "multi_thread")]
async fn a_decision_an_agent_raised_is_answered_over_the_wire() {
    use botd_domain::{DecisionAnswer, DecisionId, DecisionKind, Rejection};
    let running = Running::start_with_held_sessions().await;
    let (task, bot) = held_task(&running).await;

    let (refused, said) = tool(
        &bot,
        "raise_decision",
        serde_json::json!({"question": "Ship it?", "options": ["yes", "no"], "task": task}),
    )
    .await;
    assert!(!refused, "{said}");
    let decision: DecisionId = said["decision"].as_str().unwrap().parse().unwrap();
    // The server has a memory server configured and none running, so the
    // bot's turn has raised the attention item for that as well.
    let asked = |s: &botd_protocol::ShellSnapshot| {
        s.agent_decisions
            .iter()
            .filter(|d| d.kind == DecisionKind::Question)
            .count()
    };
    let shell = shell_where(&running, |s| asked(s) == 1).await;
    let queued = shell
        .agent_decisions
        .iter()
        .find(|d| d.kind == DecisionKind::Question)
        .unwrap();
    assert_eq!(
        (queued.decision, queued.thread, queued.task),
        (decision, bot.thread, Some(task))
    );
    assert_eq!(queued.kind, DecisionKind::Question);
    assert_eq!(queued.options, ["yes", "no"]);
    assert_eq!(shell.decisions, [], "no provider request is open");
    let listed = shell.task(task).unwrap();
    assert_eq!((listed.open_decisions, listed.needs_user), (1, true));
    assert!(
        shell
            .agent_decisions
            .iter()
            .all(|d| d.kind == DecisionKind::Question
                || d.kind
                    == DecisionKind::Attention {
                        cause: botd_domain::Attention::MemoryUnreachable
                    }),
        "{:?}",
        shell.agent_decisions
    );
    let items = u32::try_from(shell.agent_decisions.len()).unwrap();
    assert_eq!(shell.thread(bot.thread).unwrap().open_decisions, items);

    let answer = |n, answer| RequestBody::AnswerDecision {
        thread: bot.thread,
        decision,
        command_id: command(n),
        answer,
    };
    let choose = |option: &str| DecisionAnswer::Choose {
        option: option.to_owned(),
    };
    assert_eq!(
        outcome(ask(&running, answer(30, choose("maybe"))).await),
        CommandOutcome::Rejected {
            rejection: Rejection::OptionNotOffered {
                decision,
                option: "maybe".to_owned()
            }
        }
    );
    let nobody = RequestBody::AnswerDecision {
        thread: bot.thread,
        decision: DecisionId::from_u128(0x77),
        command_id: command(31),
        answer: choose("yes"),
    };
    assert!(matches!(
        outcome(ask(&running, nobody).await),
        CommandOutcome::Rejected {
            rejection: Rejection::NoSuchDecision { .. }
        }
    ));
    assert!(matches!(
        outcome(ask(&running, answer(32, choose("yes"))).await),
        CommandOutcome::Accepted { events: 2, .. }
    ));
    let shell = shell_where(&running, |s| asked(s) == 0).await;
    let listed = shell.task(task).unwrap();
    assert_eq!((listed.open_decisions, listed.needs_user), (0, false));

    // The same words again hold, and other words come too late.
    assert!(matches!(
        outcome(ask(&running, answer(33, choose("yes"))).await),
        CommandOutcome::Accepted { events: 0, .. }
    ));
    assert!(matches!(
        outcome(ask(&running, answer(34, choose("no"))).await),
        CommandOutcome::Rejected {
            rejection: Rejection::DecisionNotOpen { .. }
        }
    ));
    running.stop().await;
}
