//! Disposable recovery drill using the unmodified Rust store and daemon.
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use botd_client::domain::{
    CommandId, EVENT_SCHEMA_VERSION, LogId, ModelId, ModelSelection, PermissionMode, ProfileId,
    ProjectId, RecordedEvent, Sequence, StreamId, ThreadCommand, ThreadId, ThreadOrigin,
    ThreadSpec, ThreadStream, Timestamp, Tools,
};
use botd_client::{Client, ConnectOptions, Route, protocol::CommandOutcome};
use botd_config::{Location, Sources, XdgPaths};
use botd_server::{DatabaseSpec, try_server_lock};
use botd_store::{Batch, Cluster, ClusterSpec, Decision, Durability, Outcome, Store, Target};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::json;

const THREAD: ThreadId = ThreadId::from_u128(1);
const RENAME: CommandId = CommandId::from_u128(2);

fn paths(home: &Path) -> XdgPaths {
    XdgPaths::resolve(home, |_| None).unwrap()
}

fn spec(paths: &XdgPaths) -> ClusterSpec {
    let config = botd_config::load(&Sources {
        paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    let DatabaseSpec::Managed(spec) = DatabaseSpec::new(paths, &config).unwrap() else {
        panic!("external databases are forbidden")
    };
    spec
}

fn planner() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../blood/store-recovery/.blood/plan")
}

#[test]
#[ignore = "child process of recover_store"]
fn writer() {
    let Ok(log) = env::var("DRILL_LOG") else {
        return;
    };
    let home = env::current_dir().unwrap();
    assert_eq!(fs::read_to_string(home.join("drill")).unwrap(), log);
    let paths = paths(&home);
    let _lock = try_server_lock(&paths).unwrap().expect("writer busy");
    let mut store = open(&spec(&paths).attach().unwrap());
    println!("writer-ready");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line, "go\n");
    append(
        &mut store,
        &planner(),
        log.parse().unwrap(),
        1,
        THREAD,
        RENAME,
    );
    // No acknowledgement. The controller detects commit through another connection.
    line.clear();
    std::io::stdin().read_line(&mut line).unwrap();
}

#[test]
#[ignore = "requires Blood planner and PostgreSQL 16+"]
fn recover_store() {
    let planner = planner();
    assert!(planner.is_file(), "build the Blood planner first");
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("source");
    let restored = root.path().join("restore");
    let backup = root.path().join("backup");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&restored).unwrap();

    let source = paths(&home);
    let initial = try_server_lock(&source).unwrap().unwrap();
    let cluster = Cluster::start(&spec(&source)).unwrap();
    let target = cluster.target();
    let log = {
        let mut store = open(target);
        let log = store.log_id();
        append(
            &mut store,
            &planner,
            log,
            0,
            THREAD,
            CommandId::from_u128(1),
        );
        log
    };
    drop(initial);
    fs::write(home.join("drill"), log.to_string()).unwrap();
    crash(&home, target, log, true);
    {
        let _lock = try_server_lock(&source).unwrap().unwrap();
        let mut store = open(target);
        assert_eq!(snapshot(&mut store, log).len(), 1);
        assert!(store.read(|r| r.receipt(RENAME)).unwrap().is_none());
        assert_eq!(title(&mut store), "test");
    }
    println!("pre-commit crash rolled back event and receipt, second writer refused");
    crash(&home, target, log, false);
    let history = {
        let _lock = try_server_lock(&source).unwrap().unwrap();
        let mut store = open(target);
        append(&mut store, &planner, log, 1, THREAD, RENAME);
        assert_eq!(title(&mut store), "recovered");
        append(
            &mut store,
            &planner,
            log,
            2,
            ThreadId::from_u128(2),
            CommandId::from_u128(3),
        );
        snapshot(&mut store, log)
    };
    println!("post-commit crash recovered original receipt, next sequence 3");
    cluster.stop().unwrap();
    assert!(
        botd(&home, "backup")
            .arg(&backup)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        botd(&restored, "restore")
            .arg(&backup)
            .status()
            .unwrap()
            .success()
    );
    resume(&restored);
    let paths = paths(&restored);
    let _lock = try_server_lock(&paths).unwrap().unwrap();
    let cluster = Cluster::start(&spec(&paths)).unwrap();
    let mut store = open(cluster.target());
    let rows = snapshot(&mut store, log);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[..3], history);
    assert_eq!(rows[3].command, CommandId::from_u128(4));
    assert_eq!(rows[3].event.stream(), StreamId::Thread(THREAD));
    assert_eq!(rows[3].sequence, Sequence(4));
    assert_eq!(rows[3].version.0, 3);
    assert_eq!(title(&mut store), "resumed");
    export(log, &rows);
    println!("restored prefix identical, daemon committed sequence 4 over Wire");
}

fn open(target: &Target) -> Store {
    Store::open(target, Durability::Full).unwrap()
}

fn title(store: &mut Store) -> String {
    store.read(|r| r.thread(THREAD)).unwrap().unwrap().title
}

fn snapshot(store: &mut Store, log: LogId) -> Vec<RecordedEvent> {
    assert_eq!(store.log_id(), log);
    store
        .read(|r| {
            let rows = r.events_after(None, 5)?;
            assert_eq!(r.high_water()?, rows.last().map(|e| e.sequence));
            Ok(rows)
        })
        .unwrap()
}

// The command IDs in this drill identify immutable, one-event operations.
fn append(
    store: &mut Store,
    planner: &Path,
    log: LogId,
    after: u64,
    id: ThreadId,
    command: CommandId,
) {
    let rows = snapshot(store, log);
    let stream = StreamId::Thread(id);
    let output = Command::new(planner)
        .env_clear()
        .arg(log.to_string())
        .arg(store.log_id().to_string())
        .arg(after.to_string())
        .arg(stream.to_string())
        .arg(command.to_string())
        .arg(rows.len().to_string())
        .args(rows.iter().map(|r| {
            format!(
                "{} {} {} {}",
                r.sequence.0,
                r.event.stream(),
                r.version.0,
                r.command
            )
        }))
        .output()
        .unwrap();
    assert!(output.status.success(), "Blood refused the snapshot");
    let result = String::from_utf8(output.stdout).unwrap();
    let state: ThreadStream = store.read(|r| r.load(id)).unwrap();
    let receipt = store.read(|r| r.receipt(command)).unwrap();
    let outcome = Outcome::Accepted {
        events: Sequence(after + 1)..Sequence(after + 2),
    };
    let version = state.version().0;
    if result == format!("committed {} {version}\n", after + 1) {
        let receipt = receipt.unwrap();
        assert_eq!(receipt.stream, stream);
        assert_eq!(receipt.outcome, outcome);
        assert_eq!(rows.last().unwrap().command, command);
        return;
    }
    assert_eq!(result, format!("append {} {}\n", after + 1, version + 1));
    assert_eq!(rows.len() as u64, after);
    assert!(receipt.is_none());
    let action = if command == RENAME {
        ThreadCommand::Rename {
            title: "recovered".into(),
        }
    } else {
        ThreadCommand::Create {
            spec: ThreadSpec {
                project: ProjectId::from_u128(1),
                title: "test".into(),
                profile: ProfileId("lab".into()),
                model: ModelSelection {
                    model: ModelId("local".into()),
                    options: std::collections::BTreeMap::new(),
                },
                permission_mode: PermissionMode::ApprovalRequired,
                tools: Tools::all(),
                origin: ThreadOrigin::Session,
                ask_before: Vec::new(),
                opened_by: None,
            },
        }
    };
    let events = state.decide(&action).unwrap();
    assert_eq!(events.len(), 1);
    let committed = store
        .commit(
            state,
            Batch {
                command,
                recorded_at: Timestamp(i64::try_from(after).unwrap()),
                origin: botd_store::testing::origin(),
                steps: vec![],
                decision: Decision::Accept {
                    events,
                    effects: vec![],
                },
            },
        )
        .unwrap();
    assert!(!committed.duplicate);
    assert_eq!(committed.outcome, outcome);
    assert_eq!(committed.state.version().0, version + 1);
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn crash(home: &Path, target: &Target, log: LogId, before: bool) {
    let mut writer = Process(
        Command::new(env::current_exe().unwrap())
            .current_dir(home)
            .args(["writer", "--ignored", "--exact", "--nocapture"])
            .env_clear()
            .env("DRILL_LOG", log.to_string())
            .env("HOME", home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut lines = BufReader::new(writer.0.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().contains("writer-ready")));
    assert!(try_server_lock(&paths(home)).unwrap().is_none());
    let mut observer = target.connect().unwrap();
    if before {
        // Allow receipt reads, then block the INSERT following the event.
        observer
            .batch_execute("BEGIN; LOCK TABLE command_receipts IN SHARE MODE")
            .unwrap();
    }
    writeln!(writer.0.stdin.as_mut().unwrap(), "go").unwrap();
    if before {
        let start = Instant::now();
        loop {
            observer
                .batch_execute("SELECT pg_stat_clear_snapshot()")
                .unwrap();
            let waiting = observer
                .query_opt(
                    "SELECT pid FROM pg_stat_activity WHERE datname = current_database()
                 AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
                 AND query LIKE 'INSERT INTO command_receipts%'",
                    &[],
                )
                .unwrap();
            if let Some(row) = waiting {
                let pid: i32 = row.get(0);
                // Killing just the client could let its backend finish.
                writer.0.kill().unwrap();
                assert!(
                    observer
                        .query_one("SELECT pg_terminate_backend($1, 2000)", &[&pid])
                        .unwrap()
                        .get::<_, bool>(0)
                );
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "receipt INSERT never blocked"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        observer.batch_execute("ROLLBACK").unwrap();
    } else {
        let start = Instant::now();
        while observer
            .query_opt(
                "SELECT 1 FROM command_receipts WHERE command_id = $1",
                &[&RENAME.to_string()],
            )
            .unwrap()
            .is_none()
        {
            assert!(
                writer.0.try_wait().unwrap().is_none(),
                "writer exited before commit"
            );
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "commit never visible"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        writer.0.kill().unwrap();
    }
    assert_eq!(writer.0.wait().unwrap().signal(), Some(9));
}

fn botd(home: &Path, action: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_botd"));
    cmd.current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", env::var_os("PATH").unwrap())
        .arg(action);
    cmd
}

fn resume(home: &Path) {
    // Disable first-start bot creation so the only new event is the Wire command.
    fs::create_dir_all(paths(home).path(Location::Bots)).unwrap();
    let mut daemon = Process(botd(home, "serve").spawn().unwrap());
    let socket = paths(home).path(Location::Socket);
    let start = Instant::now();
    while !socket.exists() {
        assert!(daemon.0.try_wait().unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut rival = Process(botd(home, "serve").spawn().unwrap());
    let start = Instant::now();
    loop {
        if let Some(status) = rival.0.try_wait().unwrap() {
            assert_eq!(status.code(), Some(i32::from(botd::exit::ALREADY_RUNNING)));
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "second daemon failed to exit"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let client = Client::connect(ConnectOptions {
                routes: vec![Route::Socket(socket)],
                autostart: None,
                name: "store recovery".into(),
            })
            .await
            .unwrap();
            let result = client
                .thread_command(
                    THREAD,
                    CommandId::from_u128(4),
                    ThreadCommand::Rename {
                        title: "resumed".into(),
                    },
                )
                .await
                .unwrap();
            assert!(
                matches!(
                    result,
                    CommandOutcome::Accepted {
                        events: 1,
                        through: Some(Sequence(4))
                    }
                ),
                "{result:?}"
            );
        });
    kill_process(Pid::from_child(&daemon.0), Signal::TERM).unwrap();
    assert!(daemon.0.wait().unwrap().success());
}

fn export(log: LogId, rows: &[RecordedEvent]) {
    let destination = planner().with_file_name("history.jsonl");
    let mut file = tempfile::NamedTempFile::new_in(destination.parent().unwrap()).unwrap();
    for row in rows {
        let record = json!({
            "host": "lab", "log_id": log.to_string(), "sequence": row.sequence.0,
            "stream": row.event.stream().to_string(), "version": row.version.0,
            "schema_version": EVENT_SCHEMA_VERSION, "payload": row.event.encode().unwrap(),
        });
        writeln!(file, "{record}").unwrap();
    }
    file.persist(destination).unwrap();
}
