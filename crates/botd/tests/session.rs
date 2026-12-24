//! The server, the client runtime and `botd new`, `botd decide` and
//! `botd` together, on a temporary XDG tree, with the fake harness
//! as a real child process.

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use botd_client::domain::{
    HarnessContent, ItemContent, ItemId, ItemResult, ProfileId, ThreadCommand, ThreadId, TurnId,
    TurnPhase, UserMessage,
};
use botd_client::protocol::{CommandOutcome, ThreadStatus};
use botd_client::{Client, ConnectOptions, Route, Status, SyncState, ThreadMirror, View};
use botd_config::{Location, Sources};
use botd_engine::HarnessDriver;
use botd_engine::fake::{FakeDriver, FakeProgram};
use botd_server::Server;
use support::Home;
use tokio::sync::oneshot;

mod support;

#[test]
fn fake_harness() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

const PATIENCE: Duration = Duration::from_secs(30);

const SCRIPT: &str = "
started
stream hello from the fake
ask run ls
say hi there
complete
";

impl Home {
    fn botd(&self, args: &[&str]) -> Output {
        self.run(env!("CARGO_BIN_EXE_botd"), args)
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(self.path())
            .output()
            .expect("run botd")
    }
}

/// Starts a server in this process with the fake as its only harness.
async fn serve(home: &Home) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    serve_beating(home, botd_server::HEARTBEAT).await
}

/// [`serve`], announcing heartbeats every `heartbeat`.
async fn serve_beating(
    home: &Home,
    heartbeat: Duration,
) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    serve_with(home, SCRIPT, heartbeat).await
}

/// [`serve`], with the fake playing `script`.
async fn serve_with(
    home: &Home,
    script: &str,
    heartbeat: Duration,
) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    let log = home.path().join("fake.log");
    let server = Server::start(&paths, &config, |ledger| {
        let driver: Arc<dyn HarnessDriver> = Arc::new(FakeDriver::new(
            ProfileId("fake".to_owned()),
            FakeProgram {
                program: std::env::current_exe().unwrap(),
                args: ["fake_harness", "--exact", "--nocapture", "--test-threads=1"]
                    .map(str::to_owned)
                    .to_vec(),
            },
            script,
            Some(log),
            Arc::clone(ledger),
        ));
        vec![driver]
    })
    .await
    .unwrap()
    .heartbeat(heartbeat);
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    (stop, task)
}

async fn client(home: &Home) -> Client {
    Client::connect(ConnectOptions {
        routes: vec![Route::Socket(home.paths().path(Location::Socket))],
        autostart: None,
        name: "test".to_owned(),
    })
    .await
    .unwrap()
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The assistant messages a thread mirror holds.
fn said(view: &View<ThreadMirror>) -> Vec<String> {
    let Some(thread) = view.mirror.as_ref().and_then(|m| m.stream.thread()) else {
        return Vec::new();
    };
    thread
        .items()
        .iter()
        .filter_map(|i| match i.content() {
            ItemContent::Harness(HarnessContent::AssistantMessage { text }) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn phase(view: &View<ThreadMirror>) -> Option<TurnPhase> {
    view.mirror
        .as_ref()?
        .stream
        .thread()?
        .turns()
        .first()
        .map(botd_client::domain::Turn::phase)
}

#[tokio::test(flavor = "multi_thread")]
async fn session_start_explains_a_configured_but_unavailable_profile() {
    let home = Home::new();
    home.write_config(
        r#"[threads]
default_model = "offline/fixture"
[profiles.offline]
harness = "codex"
binary = "/private-fixture/binary"
[hosts.far]
routes = [{kind = "socket"}]
"#,
    );
    let (stop, served) = serve(&home).await;
    for args in [&["new", "hello"][..], &["ask", "--here", "hello"]] {
        let output = home.botd(args);
        let (_, error) = text(&output);
        assert!(!output.status.success());
        assert!(
            error.contains("profile `offline` is configured locally"),
            "{error}"
        );
        assert!(error.contains("botd status"), "{error}");
        assert!(!error.contains("private-fixture"));
    }
    let remote = home.botd(&[
        "--host",
        "far",
        "new",
        "--project",
        home.path().to_str().unwrap(),
        "hello",
    ]);
    let (_, error) = text(&remote);
    assert!(!remote.status.success());
    assert!(error.contains("Check the profile name"), "{error}");
    assert!(!error.contains("configured locally"));
    let unknown = home.botd(&["-c", "ask.model=missing/fixture", "ask", "--here", "hello"]);
    let (_, error) = text(&unknown);
    assert!(!unknown.status.success());
    assert!(error.contains("Check the profile name"), "{error}");
    assert!(!error.contains("configured locally"));
    assert_eq!(text(&home.botd(&["sessions", "--json"])).0.trim(), "[]");
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_sessions_reuse_the_same_project_through_a_symlink() {
    let home = Home::new();
    let root = home.path().join("real project");
    let alias = home.path().join("alias project");
    std::fs::create_dir(&root).unwrap();
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    let canonical = root.canonicalize().unwrap();
    let (stop, served) = serve(&home).await;
    let mut sessions = Vec::new();

    for (path, title) in [(&root, "Real path session"), (&alias, "Alias path session")] {
        let result = home.botd(&[
            "new",
            "--project",
            path.to_str().unwrap(),
            "--title",
            title,
            "hello",
        ]);
        let (out, err) = text(&result);
        assert!(result.status.success(), "{err}");
        sessions.push((out.trim().parse::<ThreadId>().unwrap(), title));
    }

    let client = client(&home).await;
    let mut shell = client.subscribe_shell();
    let view = tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|view| {
            view.mirror.as_ref().is_some_and(|mirror| {
                sessions
                    .iter()
                    .all(|(id, _)| mirror.shell.thread(*id).is_some())
            })
        }),
    )
    .await
    .expect("both sessions arrive")
    .unwrap();
    let shell = &view.mirror.as_ref().unwrap().shell;
    let project = shell
        .projects
        .iter()
        .find(|p| Path::new(&p.root) == canonical)
        .unwrap();
    assert_eq!(
        shell
            .projects
            .iter()
            .filter(|p| Path::new(&p.root).canonicalize().ok().as_ref() == Some(&canonical))
            .count(),
        1,
    );
    for (id, title) in sessions {
        let session = shell.thread(id).unwrap();
        assert_eq!(session.project, project.id);
        assert_eq!(session.title, title);
    }
    drop(view);
    let _ = stop.send(());
    served.await.unwrap();
}

#[expect(clippy::too_many_lines, reason = "one story from start to restart")]
#[tokio::test(flavor = "multi_thread")]
async fn a_session_started_from_the_command_line_runs_and_takes_a_decision() {
    let home = Home::new();
    let project = home.path().join("demo");
    std::fs::create_dir(&project).unwrap();
    let (stop, served) = serve(&home).await;

    let new = home.botd(&[
        "new",
        "--project",
        project.to_str().unwrap(),
        "list",
        "the",
        "files",
    ]);
    let (out, err) = text(&new);
    assert!(new.status.success(), "{err}");
    let thread: ThreadId = out
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("{out:?}: {e}"));

    let client = client(&home).await;
    let mut shell = client.subscribe_shell();
    let mut transcript = client.subscribe_thread(thread);

    // The shell shows the project, the thread waiting, and its decision.
    let view = tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| {
            v.mirror
                .as_ref()
                .is_some_and(|m| !m.shell.decisions.is_empty())
        }),
    )
    .await
    .expect("a decision opens")
    .unwrap();
    let mirror = view.mirror.as_ref().unwrap();
    let canonical = project.canonicalize().unwrap();
    // Beside the project of the session is the home of chief.
    assert!(
        mirror
            .shell
            .projects
            .iter()
            .any(|p| Path::new(&p.root) == canonical)
    );
    let summary = mirror.shell.thread(thread).expect("the thread's summary");
    assert_eq!(summary.title, "list the files");
    assert_eq!(summary.status, ThreadStatus::Waiting);
    assert_eq!(summary.open_decisions, 1);
    let request = mirror.shell.decisions[0].request;
    drop(view);

    // The transcript mirror sees the same wait, and the streamed text.
    let view = tokio::time::timeout(
        PATIENCE,
        transcript.wait_for(|v| phase(v) == Some(TurnPhase::WaitingOnUser)),
    )
    .await
    .expect("the turn waits")
    .unwrap();
    assert_eq!(view.sync, SyncState::Live);
    drop(view);

    // `botd decide` lists it and answers it by a prefix of its id.
    let listed = home.botd(&["decide"]);
    let (out, err) = text(&listed);
    assert!(listed.status.success(), "{err}");
    assert!(out.contains(&request.to_string()), "{out}");
    assert!(
        out.contains("run ls") && out.contains("allow, deny"),
        "{out}"
    );
    let prefix = &request.to_string()[..8];
    let wrong = home.botd(&["decide", prefix, "maybe"]);
    assert!(!wrong.status.success());
    assert!(text(&wrong).1.contains("allow, deny"), "{}", text(&wrong).1);
    let answered = home.botd(&["decide", prefix, "allow"]);
    assert!(answered.status.success(), "{}", text(&answered).1);

    // The turn settles with the fake's reply, in both mirrors.
    let view = tokio::time::timeout(
        PATIENCE,
        transcript.wait_for(|v| phase(v) == Some(TurnPhase::Completed)),
    )
    .await
    .expect("the turn settles")
    .unwrap();
    assert_eq!(said(&view), ["hello from the fake", "hi there"]);
    assert_eq!(view.mirror.as_ref().unwrap().streaming, []);
    drop(view);
    tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| {
            v.mirror.as_ref().is_some_and(|m| {
                m.shell.decisions.is_empty()
                    && m.shell
                        .thread(thread)
                        .is_some_and(|t| t.status == ThreadStatus::Idle)
            })
        }),
    )
    .await
    .expect("the shell shows the thread idle")
    .unwrap();

    // A second session on the same folder reuses the project.
    let again = home.botd(&["new", "--project", project.to_str().unwrap()]);
    assert!(again.status.success(), "{}", text(&again).1);
    let view = tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| {
            v.mirror
                .as_ref()
                .is_some_and(|m| m.shell.threads.iter().filter(|t| t.bot.is_none()).count() == 2)
        }),
    )
    .await
    .expect("the second thread appears")
    .unwrap();
    let shell = &view.mirror.as_ref().unwrap().shell;
    assert_eq!(
        shell.projects.iter().filter(|p| p.title != "chief").count(),
        1
    );
    drop(view);

    // The server restarts: the client reconnects, resumes and stays live.
    let mut status = client.status();
    stop.send(()).unwrap();
    served.await.unwrap();
    tokio::time::timeout(
        PATIENCE,
        status.wait_for(|s| matches!(s, Status::Disconnected { .. })),
    )
    .await
    .expect("the client sees the drop")
    .unwrap();
    assert_eq!(transcript.view().sync, SyncState::Stale);
    let (stop, served) = serve(&home).await;
    let live = tokio::time::timeout(PATIENCE, transcript.wait_for(|v| v.sync == SyncState::Live))
        .await
        .is_ok();
    assert!(
        live,
        "the thread resubscribes: {:?} {:?}",
        client.status().borrow(),
        transcript.view().sync
    );
    assert_eq!(
        said(&transcript.view()),
        ["hello from the fake", "hi there"]
    );
    stop.send(()).unwrap();
    served.await.unwrap();
}

/// The daemon owns the queue while every viewer is gone. Hold the first
/// turn at a decision so none of the three follow-ups can race cancellation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_survives_reconnect_without_delivering_the_cancelled_middle() {
    let home = Home::new();
    home.write_config("[memory]\nserver = \"off\"\n");
    let script = "started\nask fixture\ncomplete\n---\nstarted\nsay first reply\ncomplete\n---\nstarted\nsay last reply\ncomplete";
    let (stop, served) = serve_with(&home, script, botd_server::HEARTBEAT).await;
    let created = home.botd(&["new", "--project", home.path().to_str().unwrap(), "hold"]);
    assert!(created.status.success(), "{}", text(&created).1);
    let id: ThreadId = text(&created).0.trim().parse().unwrap();
    let initial = client(&home).await;
    let status = initial.status().borrow().clone();
    assert!(matches!(status, Status::Connected { .. }));
    let mut live = initial.subscribe_thread(id);
    let before = tokio::time::timeout(
        PATIENCE,
        live.wait_for(|v| phase(v) == Some(TurnPhase::WaitingOnUser)),
    )
    .await
    .unwrap()
    .unwrap();
    let held = before.mirror.as_ref().unwrap().stream.thread().unwrap();
    let project = held.project();
    let binding = held.native_thread().unwrap().clone();
    let decision = held.requests()[0].id();
    drop(before);

    let turns = [1, 2, 3].map(|n| TurnId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0000 + n));
    let (key, command) = queue_three(&initial, id, turns).await;
    let mut connection = initial.status();
    drop(live);
    drop(initial);
    // Wait for the client task to exit before opening a fresh socket.
    tokio::time::timeout(PATIENCE, connection.wait_for(|_| false))
        .await
        .unwrap()
        .unwrap_err();

    let attached = client(&home).await;
    assert_eq!(*attached.status().borrow(), status);
    let mut mirror = attached.subscribe_thread(id);
    let snapshot = tokio::time::timeout(PATIENCE, mirror.wait_for(|v| v.sync == SyncState::Live))
        .await
        .unwrap()
        .unwrap();
    let thread = snapshot.mirror.as_ref().unwrap().stream.thread().unwrap();
    assert_eq!((thread.id(), thread.project()), (id, project));
    assert_eq!(thread.native_thread(), Some(&binding));
    assert_eq!(thread.requests()[0].id(), decision);
    assert_eq!(thread.turns().len(), 4);
    assert_eq!(
        turns.map(|t| thread.turn(t).unwrap().phase()),
        [TurnPhase::Queued, TurnPhase::Cancelled, TurnPhase::Queued]
    );
    drop(snapshot);

    // A reconnecting sender may retry its original command id.
    let retry = attached.thread_command(id, key, command).await.unwrap();
    assert!(
        matches!(retry, CommandOutcome::Accepted { .. }),
        "{retry:?}"
    );
    let denied = home.botd(&["decide", &decision.to_string(), "deny"]);
    assert!(denied.status.success(), "{}", text(&denied).1);
    let finished = tokio::time::timeout(
        PATIENCE,
        mirror.wait_for(|v| {
            v.mirror
                .as_ref()
                .and_then(|m| m.stream.thread())
                .and_then(|t| t.turn(turns[2]))
                .is_some_and(|t| t.phase() == TurnPhase::Completed)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let thread = finished.mirror.as_ref().unwrap().stream.thread().unwrap();
    assert_eq!(thread.native_thread(), Some(&binding));
    check_delivery(&home, &finished, turns);
    drop(finished);
    stop.send(()).unwrap();
    served.await.unwrap();
}

async fn queue_three(
    initial: &Client,
    id: ThreadId,
    turns: [TurnId; 3],
) -> (botd_client::domain::CommandId, ThreadCommand) {
    let mut commands = turns
        .into_iter()
        .zip(["first", "middle", "last"])
        .map(|(turn, prompt)| {
            let command = ThreadCommand::SendMessage {
                turn,
                item: ItemId::from_uuid(botd_client::command_id().as_uuid()),
                message: UserMessage {
                    text: prompt.into(),
                    attachments: vec![],
                },
            };
            (botd_client::command_id(), command)
        })
        .collect::<Vec<_>>();
    for (key, command) in &commands {
        let out = initial
            .thread_command(id, *key, command.clone())
            .await
            .unwrap();
        assert!(matches!(out, CommandOutcome::Accepted { .. }), "{out:?}");
    }
    let cancel = ThreadCommand::CancelQueuedTurn { turn: turns[1] };
    let result = initial
        .thread_command(id, botd_client::command_id(), cancel)
        .await
        .unwrap();
    assert!(
        matches!(result, CommandOutcome::Accepted { events: 1, .. }),
        "{result:?}"
    );
    commands.pop().unwrap()
}

fn check_delivery(home: &Home, finished: &View<ThreadMirror>, turns: [TurnId; 3]) {
    use botd_client::domain::{ClosedStatus, TurnOutcome};
    let thread = finished.mirror.as_ref().unwrap().stream.thread().unwrap();
    assert_eq!(thread.turns().len(), 4);
    assert_eq!(said(finished), ["first reply", "last reply"]);
    for t in [turns[0], turns[2]] {
        let delivered = thread.turn(t).unwrap();
        assert!(delivered.prompt_delivered());
        assert_eq!(delivered.outcome(), Some(&TurnOutcome::Completed));
    }
    let middle = thread.turn(turns[1]).unwrap();
    assert_eq!(middle.phase(), TurnPhase::Cancelled);
    assert!(!middle.prompt_delivered());
    assert_eq!(middle.outcome(), None);
    assert_eq!(
        thread
            .item(middle.prompt())
            .unwrap()
            .outcome()
            .unwrap()
            .status,
        ClosedStatus::Interrupted
    );
    let log = std::fs::read_to_string(home.path().join("fake.log")).unwrap();
    let deliveries = log
        .lines()
        .filter_map(|line| line.strip_prefix("start_turn "))
        .collect::<Vec<_>>();
    assert_eq!(deliveries, ["hold", "first", "last"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_who_runs_botd_session_with_a_server_up_is_pointed_to_botui_and_ask() {
    let home = Home::new();
    let (stop, task) = serve(&home).await;
    let id = "4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b";
    for args in [
        ["session", "show", id],
        ["session", "send", id],
        ["session", "stop", id],
    ] {
        let mut args = args.to_vec();
        if args[1] == "send" {
            args.push("hello");
        }
        let out = home.botd(&args);
        let (stdout, stderr) = text(&out);
        assert!(!out.status.success(), "{args:?}: {stdout}");
        assert!(
            stderr.contains("for a bot's agent") && stderr.contains("botui attach --session"),
            "{args:?}: {stderr}"
        );
    }
    stop.send(()).unwrap();
    task.await.unwrap();
}

/// Pipe all three streams so neither the question nor a decision can use a terminal.
async fn piped_ask(home: &Home, mode: &str, input: &str) -> Output {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt as _;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_botd"))
        .args(["ask", "--mode", mode])
        .env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .current_dir(home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .await
        .unwrap();
    tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .expect("ask must not wait for terminal input")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn piped_ask_separates_replies_refusals_and_turn_failures() {
    let home = Home::new();
    home.write_config("[memory]\nserver = \"off\"\n");
    let script = "started\nask synthetic approval\nstream safe reply\ncomplete";
    let (stop, served) = serve_with(&home, script, botd_server::HEARTBEAT).await;

    let refused = piped_ask(&home, "continue", "must not run\n").await;
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(refused.stdout, b"");
    assert!(text(&refused).1.contains("needs a terminal"));

    let reply = piped_ask(&home, "once", "piped question\n").await;
    let (out, err) = text(&reply);
    assert_eq!(reply.status.code(), Some(0), "{err}");
    assert_eq!(out.trim(), "safe reply");
    assert!(
        err.contains("declined") && err.contains("synthetic approval"),
        "{err}"
    );
    assert!(err.contains("botd ask -r"));
    stop.send(()).unwrap();
    served.await.unwrap();
    let log = std::fs::read_to_string(home.path().join("fake.log")).unwrap();
    assert!(!log.contains("must not run"));
    assert_eq!(log.matches("piped question").count(), 1);
    let answers = log
        .lines()
        .filter(|line| line.starts_with("answer "))
        .collect::<Vec<_>>();
    assert_eq!(answers, ["answer r1 deny"]);

    let (stop, served) = serve_with(
        &home,
        "started\nfail synthetic failure",
        botd_server::HEARTBEAT,
    )
    .await;
    let failed = piped_ask(&home, "once", "second question\n").await;
    let (_, err) = text(&failed);
    assert_eq!(failed.status.code(), Some(1), "{err}");
    assert_eq!(failed.stdout, b"");
    assert!(err.contains("the turn failed: synthetic failure"), "{err}");
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_client_stays_connected() {
    let home = Home::new();
    let heartbeat = Duration::from_millis(100);
    let (stop, served) = serve_beating(&home, heartbeat).await;
    let client = client(&home).await;
    let mut shell = client.subscribe_shell();
    tokio::time::timeout(PATIENCE, shell.wait_for(|v| v.sync == SyncState::Live))
        .await
        .expect("the shell goes live")
        .unwrap();

    // Ten times the server's patience, with nothing to say.
    let mut status = client.status();
    assert!(matches!(
        *status.borrow_and_update(),
        Status::Connected { .. }
    ));
    tokio::time::sleep(heartbeat * 30).await;
    assert!(
        !status.has_changed().unwrap(),
        "the connection dropped: {:?}",
        *status.borrow()
    );
    assert!(matches!(*status.borrow(), Status::Connected { .. }));
    assert_eq!(shell.view().sync, SyncState::Live);
    stop.send(()).unwrap();
    served.await.unwrap();
}

/// The first start gives the person chief, `botd bots` lists it, and chief's
/// standing thread is no session: `botd sessions` leaves it out.
#[tokio::test(flavor = "multi_thread")]
async fn bots_lists_chief_and_sessions_leaves_its_standing_thread_out() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;

    let bots = home.botd(&["bots"]);
    let (out, err) = text(&bots);
    assert!(bots.status.success(), "{err}");
    assert!(out.starts_with("chief  idle  "), "{out}");
    assert!(out.contains("(default)"), "{out}");

    let json = home.botd(&["bots", "--json"]);
    let listed: Vec<serde_json::Value> = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(listed.len(), 1);
    let thread = listed[0]["standing_thread"].as_str().unwrap().to_owned();
    assert!(out.contains(&thread), "{out}");

    let sessions = home.botd(&["sessions"]);
    assert!(
        text(&sessions).1.contains("no sessions"),
        "{}",
        text(&sessions).1
    );
    assert_eq!(text(&sessions).0, "");

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn botd_status_shows_each_profiles_sessions_and_its_cap() {
    let home = Home::new();
    home.write_config("[profiles.fake]\nharness = \"claude\"\nmax_sessions = 2\n");
    let project = home.path().join("demo");
    std::fs::create_dir(&project).unwrap();
    let (stop, served) = serve(&home).await;
    let status = || text(&home.botd(&["status"])).0;
    assert!(
        status().contains("\n  sessions fake 0 of 2\n"),
        "{}",
        status()
    );

    let new = home.botd(&["new", "--project", project.to_str().unwrap(), "hello"]);
    assert!(new.status.success(), "{}", text(&new).1);
    let mut shell = client(&home).await.subscribe_shell();
    tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| {
            v.mirror
                .as_ref()
                .is_some_and(|m| !m.shell.decisions.is_empty())
        }),
    )
    .await
    .expect("a decision opens")
    .unwrap();
    assert!(
        status().contains("\n  sessions fake 1 of 2\n"),
        "{}",
        status()
    );

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[test]
fn a_command_starts_a_server_when_none_runs_and_a_second_server_is_refused() {
    let home = Home::new();
    let listed = home.botd(&["decide"]);
    let (out, err) = text(&listed);
    assert!(listed.status.success(), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(err.contains("no decisions are waiting"), "{err}");

    let record = home.paths().path(Location::RuntimeRecord);
    let record: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&record).unwrap()).unwrap();
    let pid = record["pid"].as_i64().unwrap();

    let second = home.botd(&["serve"]);
    assert_eq!(second.status.code(), Some(4), "{}", text(&second).1);
    assert!(text(&second).1.contains("another botd server is running"));

    // The started server took no variable this test did not pass on.
    let environ = std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    assert!(!environ.windows(5).any(|w| w == b"BOTD_"));

    let killed = Command::new("kill").arg(pid.to_string()).status().unwrap();
    assert!(killed.success());
}

/// A folder holding a `botd-mem` that records its arguments in `args`.
fn fake_botd_mem(home: &Home) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let bin = home.path().join("fake-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let program = bin.join("botd-mem");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho \"$@\" > {}\n",
            home.path().join("botd-mem-args").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn botd_with_path(home: &Home, path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_botd"))
        .args(args)
        .env_clear()
        .envs(home.vars())
        .env("PATH", path)
        .current_dir(home.path())
        .output()
        .expect("run botd")
}

#[test]
fn service_install_writes_botds_unit_and_runs_botd_mems_install() {
    let home = Home::new();
    let unit = if cfg!(target_os = "macos") {
        home.path().join("Library/LaunchAgents/sh.botd.botd.plist")
    } else {
        home.path().join("config/systemd/user/botd.service")
    };
    let bin = fake_botd_mem(&home);
    let installed = botd_with_path(&home, &bin, &["service", "install"]);
    let (out, err) = text(&installed);
    assert!(installed.status.success(), "{err}");
    let written = std::fs::read_to_string(&unit).unwrap();
    assert!(written.contains(env!("CARGO_BIN_EXE_botd")), "{written}");
    assert!(out.contains(&unit.display().to_string()), "{out}");
    if !cfg!(target_os = "macos") {
        // One already running is not a failure to restart from.
        assert!(written.contains("SuccessExitStatus=4"), "{written}");
        assert_eq!(out.matches("loginctl enable-linger").count(), 1, "{out}");
    }
    // botd-mem wrote its own unit; botd wrote none for it.
    let args = std::fs::read_to_string(home.path().join("botd-mem-args")).unwrap();
    assert_eq!(args.trim(), "service install");
    assert!(!unit.with_file_name("botd-mem.service").exists());

    // With no botd-mem on PATH the error says so.
    let none = Home::new();
    let empty = none.path().join("empty-bin");
    std::fs::create_dir(&empty).unwrap();
    let failed = botd_with_path(&none, &empty, &["service", "install"]);
    let (_, err) = text(&failed);
    assert_eq!(failed.status.code(), Some(1), "{err}");
    assert!(err.contains("botd-mem is not on PATH"), "{err}");

    // With another memory server, botd-mem is left alone.
    let other = Home::new();
    let bin = fake_botd_mem(&other);
    let installed = botd_with_path(
        &other,
        &bin,
        &["-c", "memory.server=off", "service", "install"],
    );
    assert!(installed.status.success(), "{}", text(&installed).1);
    assert!(!other.path().join("botd-mem-args").exists());
}

#[test]
fn botd_status_shows_which_memory_server_answers() {
    let home = Home::new();
    let paths = home.paths();
    let status = home.botd(&["status"]);
    let (out, err) = text(&status);
    assert!(status.status.success(), "{err}");
    let socket = paths.path(Location::MemorySocket);
    let section = format!(
        "memory\n  server   botd-mem\n  service  not installed\n  answers  no\n  socket   {}\n",
        socket.display()
    );
    assert!(out.ends_with(&section), "{out}");
    assert!(
        out.starts_with("botd\n  service  not installed\n  running  no\n"),
        "{out}"
    );

    // Whatever listens on the socket is a server that answers.
    std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let (out, _) = text(&home.botd(&["status"]));
    assert!(out.contains("  answers  yes\n"), "{out}");

    // botd-mem's own unit is only looked for.
    let unit = if cfg!(target_os = "macos") {
        home.path()
            .join("Library/LaunchAgents/sh.botd.botd-mem.plist")
    } else {
        home.path().join("config/systemd/user/botd-mem.service")
    };
    std::fs::create_dir_all(unit.parent().unwrap()).unwrap();
    std::fs::write(&unit, "").unwrap();
    let (out, _) = text(&home.botd(&["status"]));
    assert!(out.contains("  service  installed, "), "{out}");

    let (out, _) = text(&home.botd(&["-c", "memory.server=off", "status"]));
    assert!(out.ends_with("memory\n  server   off\n"), "{out}");
    let (out, _) = text(&home.botd(&["-c", "memory.server=/tmp/other.sock", "status"]));
    assert!(
        out.ends_with("  server   your own\n  answers  no\n  socket   /tmp/other.sock\n"),
        "{out}"
    );
}

/// The item of the first command in a thread mirror, with its result.
fn command_result(view: &View<ThreadMirror>, turn: usize) -> Option<(ItemId, ItemResult)> {
    let thread = view.mirror.as_ref()?.stream.thread()?;
    let turn = thread.turns().get(turn)?.id();
    thread.items().iter().find_map(|i| match i.content() {
        ItemContent::Harness(HarnessContent::Command { .. }) if i.turn() == turn => {
            Some((i.id(), i.result()?.clone()))
        }
        _ => None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_leaves_output_out_and_it_is_fetched_on_demand() {
    let home = Home::new();
    let project = home.path().join("demo");
    std::fs::create_dir(&project).unwrap();
    let output = "y".repeat(60 * 1024);
    let script = format!(
        "started\ncommand cat big\ndone {output}\ncomplete\n---\nstarted\ncommand cat big\ndone {output}\ncomplete\n"
    );
    let (stop, served) = serve_with(&home, &script, botd_server::HEARTBEAT).await;
    let new = home.botd(&["new", "--project", project.to_str().unwrap(), "cat it"]);
    assert!(new.status.success(), "{}", text(&new).1);
    let thread: ThreadId = text(&new).0.trim().parse().unwrap();
    let client = client(&home).await;

    // Wait for the first turn to settle, then take a fresh snapshot.
    let mut first = client.subscribe_thread(thread);
    tokio::time::timeout(
        PATIENCE,
        first.wait_for(|v| phase(v) == Some(TurnPhase::Completed)),
    )
    .await
    .expect("the first turn settles")
    .unwrap();
    drop(first);
    let mut transcript = client.subscribe_thread(thread);
    let view = tokio::time::timeout(PATIENCE, transcript.wait_for(|v| v.sync == SyncState::Live))
        .await
        .expect("a snapshot")
        .unwrap();
    let (item, result) = command_result(&view, 0).expect("the command's result");
    assert_eq!(
        result,
        ItemResult::Command {
            output: String::new(),
            exit_code: Some(0)
        },
        "a snapshot carries no output body"
    );
    assert!(view.mirror.as_ref().unwrap().elided.contains(&item));
    drop(view);
    let fetched = client.item_output(thread, item).await.unwrap();
    assert_eq!(
        fetched,
        Some(ItemResult::Command {
            output: output.clone(),
            exit_code: Some(0)
        })
    );

    // A live event carries its body.
    let sent = client
        .thread_command(
            thread,
            botd_client::command_id(),
            ThreadCommand::SendMessage {
                turn: TurnId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0101),
                item: ItemId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0102),
                message: UserMessage {
                    text: "again".to_owned(),
                    attachments: Vec::new(),
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(sent, CommandOutcome::Accepted { .. }), "{sent:?}");
    let view = tokio::time::timeout(
        PATIENCE,
        transcript.wait_for(|v| command_result(v, 1).is_some()),
    )
    .await
    .expect("the second command ends")
    .unwrap();
    let (live, result) = command_result(&view, 1).unwrap();
    assert_eq!(
        result,
        ItemResult::Command {
            output,
            exit_code: Some(0)
        }
    );
    assert!(!view.mirror.as_ref().unwrap().elided.contains(&live));
    drop(view);
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_too_large_for_a_frame_fails_alone() {
    let home = Home::new();
    let project = home.path().join("demo");
    std::fs::create_dir(&project).unwrap();
    let (stop, served) = serve(&home).await;
    let client = client(&home).await;
    let new = home.botd(&["new", "--project", project.to_str().unwrap()]);
    assert!(new.status.success(), "{}", text(&new).1);
    let thread: ThreadId = text(&new).0.trim().parse().unwrap();

    // A title and a message of 9 MiB each: either fits in a frame, both do
    // not, and the turn waits on a decision, so no window leaves it out.
    let big = "x".repeat(9 * 1024 * 1024);
    let renamed = client
        .thread_command(
            thread,
            botd_client::command_id(),
            ThreadCommand::Rename { title: big.clone() },
        )
        .await
        .unwrap();
    assert!(
        matches!(renamed, CommandOutcome::Accepted { .. }),
        "{renamed:?}"
    );
    let sent = client
        .thread_command(
            thread,
            botd_client::command_id(),
            ThreadCommand::SendMessage {
                turn: TurnId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0201),
                item: ItemId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0202),
                message: UserMessage {
                    text: big,
                    attachments: Vec::new(),
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(sent, CommandOutcome::Accepted { .. }), "{sent:?}");

    let mut status = client.status();
    assert!(matches!(
        *status.borrow_and_update(),
        Status::Connected { .. }
    ));
    let mut shell = client.subscribe_shell();
    tokio::time::timeout(PATIENCE, shell.wait_for(|v| v.sync == SyncState::Live))
        .await
        .expect("the shell goes live")
        .unwrap();
    let mut transcript = client.subscribe_thread(thread);
    let view = tokio::time::timeout(
        PATIENCE,
        transcript.wait_for(|v| matches!(v.sync, SyncState::Failed(_))),
    )
    .await
    .expect("the thread subscription fails")
    .unwrap();
    assert!(
        matches!(&view.sync, SyncState::Failed(m) if m.contains("frame")),
        "{:?}",
        view.sync
    );
    drop(view);
    // Give a reconnect loop time to show itself.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        !status.has_changed().unwrap(),
        "the connection dropped: {:?}",
        *status.borrow()
    );
    assert_eq!(shell.view().sync, SyncState::Live);
    assert!(client.describe_server().await.is_ok());
    drop(transcript);
    stop.send(()).unwrap();
    served.await.unwrap();
}

/// What each session the fake opened was told of its project's trust, once
/// it opened `n`.
async fn opened(home: &Home, n: usize) -> Vec<String> {
    let log = home.path().join("fake.log");
    let until = std::time::Instant::now() + PATIENCE;
    loop {
        let opens: Vec<String> = std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("sent open_session ").map(str::to_owned))
            .collect();
        if opens.len() >= n {
            return opens;
        }
        assert!(std::time::Instant::now() < until, "{opens:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_runs_with_its_own_agent_config_only_once_trusted() {
    let home = Home::new();
    let project = home.path().join("demo");
    std::fs::create_dir(&project).unwrap();
    let folder = project.to_str().unwrap();
    let (stop, served) =
        serve_with(&home, "started\nsay hi\ncomplete\n", botd_server::HEARTBEAT).await;

    // A folder the server has no project for is refused.
    let refused = home.botd(&["project", "trust", folder]);
    let (_, err) = text(&refused);
    assert!(!refused.status.success());
    assert!(err.contains("is not a project"), "{err}");

    // A new project is untrusted.
    let new = home.botd(&["new", "--project", folder, "hi"]);
    assert!(new.status.success(), "{}", text(&new).1);
    assert_eq!(opened(&home, 1).await, ["untrusted"]);

    let trust = home.botd(&["project", "trust", folder]);
    let (out, err) = text(&trust);
    assert!(trust.status.success(), "{err}");
    assert!(out.starts_with("trusted "), "{out}");
    let again = home.botd(&["project", "trust", folder]);
    assert!(
        text(&again).0.contains("already trusted"),
        "{:?}",
        text(&again)
    );

    let new = home.botd(&["new", "--project", folder, "hi"]);
    assert!(new.status.success(), "{}", text(&new).1);
    assert_eq!(opened(&home, 2).await, ["untrusted", "trusted"]);

    let untrust = home.botd(&["project", "untrust", folder]);
    let (out, err) = text(&untrust);
    assert!(untrust.status.success(), "{err}");
    assert!(out.starts_with("stopped trusting "), "{out}");
    let new = home.botd(&["new", "--project", folder, "hi"]);
    assert!(new.status.success(), "{}", text(&new).1);
    assert_eq!(
        opened(&home, 3).await,
        ["untrusted", "trusted", "untrusted"]
    );

    stop.send(()).unwrap();
    served.await.unwrap();
}

/// A title and a project title are the person's or an agent's words, so
/// `botd sessions` prints them without the controls that move a cursor.
#[tokio::test(flavor = "multi_thread")]
async fn sessions_lists_a_title_with_no_control_characters() {
    let home = Home::new();
    let project = home.path().join("demo");
    std::fs::create_dir(&project).unwrap();
    let (stop, served) = serve(&home).await;

    let hostile = "fix\u{1b}]0;owned\u{7} it\rnow";
    let new = home.botd(&[
        "new",
        "--project",
        project.to_str().unwrap(),
        "--title",
        hostile,
        "hello",
    ]);
    assert!(new.status.success(), "{}", text(&new).1);
    let listed = home.botd(&["sessions"]);
    let (out, err) = text(&listed);
    assert!(listed.status.success(), "{err}");
    assert!(out.contains("fix ]0;owned  it now"), "{out:?}");
    assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_reached_through_a_bridge_sees_the_same_server() {
    let home = Home::new();
    let bot = env!("CARGO_BIN_EXE_botd");
    home.write_config(&format!(
        r#"[hosts.far]
routes = [
  {{ kind = "bridge", command = ["false"] }},
  {{ kind = "bridge", command = ["{bot}", "bridge"] }},
]

[hosts.broken]
routes = [{{ kind = "bridge", command = ["sh", "-c", "echo no route to nas >&2"] }}]

[hosts.local]
autostart = false
"#
    ));
    let (stop, served) = serve(&home).await;

    // The first route fails, so the second, through `botd bridge`, is used.
    let bots = home.botd(&["--host", "far", "bots"]);
    let (out, err) = text(&bots);
    assert!(bots.status.success(), "{err}");
    assert!(out.starts_with("chief  idle  "), "{out}");

    // A bridge that fails says what its command printed.
    let broken = home.botd(&["--host", "broken", "bots"]);
    assert!(!broken.status.success());
    assert!(
        text(&broken).1.contains("no route to nas"),
        "{}",
        text(&broken).1
    );

    // A folder here means nothing there, and some commands act here only.
    let new = home.botd(&["--host", "far", "new", "hello"]);
    assert!(!new.status.success());
    assert!(
        text(&new)
            .1
            .contains("name the project by its full path there"),
        "{}",
        text(&new).1
    );
    let config = home.botd(&["--host", "far", "config", "check"]);
    assert!(!config.status.success());
    assert!(
        text(&config).1.contains("works on this machine only"),
        "{}",
        text(&config).1
    );

    let unknown = home.botd(&["--host", "moon", "bots"]);
    assert!(!unknown.status.success());
    assert!(
        text(&unknown)
            .1
            .contains("no host `moon` in `[hosts]`; known hosts: broken, far, local"),
        "{}",
        text(&unknown).1
    );

    stop.send(()).unwrap();
    served.await.unwrap();
}

/// Pair through the public CLI, then open the host as a Rust front end does.
async fn paired_client(server: &Home, role: &str, check_cli: bool) -> Client {
    let device = Home::new();
    let code = server.botd(&["pair", "--role", role, "--json"]);
    assert!(code.status.success(), "{}", text(&code).1);
    let code: serde_json::Value = serde_json::from_slice(&code.stdout).unwrap();
    let add = device.botd(&[
        "host",
        "add",
        "fixture",
        code["uri"].as_str().unwrap(),
        "--device",
        role,
    ]);
    assert!(add.status.success(), "{}", text(&add).1);
    if check_cli {
        let listed = device.botd(&["--host", "fixture", "bots", "--json"]);
        assert!(listed.status.success(), "{}", text(&listed).1);
        let rows: Vec<botd_client::protocol::ContactEntry> =
            serde_json::from_slice(&listed.stdout).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name.as_str(), "chief");
        assert_eq!(
            rows[0].avatar,
            Some(botd_client::protocol::ContactAvatar::Orbit)
        );
        let output = String::from_utf8(listed.stdout).unwrap();
        for secret in ["blink", "hidden", "avatars/", ".png", "avatar_still"] {
            assert!(!output.contains(secret));
        }
    }
    let paths = device.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    let host = botd_client::Host::pick(&config, &paths, Some("fixture")).unwrap();
    Client::connect(ConnectOptions {
        routes: host.routes,
        autostart: None,
        name: "contacts".to_owned(),
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn paired_contacts_do_not_follow_a_name_to_another_daemon() {
    use botd_client::{ContactError, domain::BotId};

    let mut servers = Vec::new();
    for name in ["home", "office"] {
        let home = Home::new();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        home.write_config(&format!(
            "[server]\nname = \"{name}\"\nlisten = [\"127.0.0.1:{port}\"]\n"
        ));
        write_contact_bots(&home);
        let served = serve(&home).await;
        servers.push((home, served));
    }
    let home = paired_client(&servers[0].0, "operator", true).await;
    let office = paired_client(&servers[1].0, "operator", true).await;
    let observer = paired_client(&servers[0].0, "observer", true).await;
    let first = home.contacts().await.unwrap();
    let second = office.contacts().await.unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!(first[0].address.to_string(), "chief@home");
    assert_eq!(second[0].address.to_string(), "chief@office");
    assert_ne!(first[0].key.fingerprint, second[0].key.fingerprint);
    assert_eq!(observer.contacts().await.unwrap(), first);
    observer_cannot_administer(&observer).await;
    let contact = &first[0];
    let private = home
        .add_contact("hidden@home".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(
        private.avatar,
        Some(botd_client::protocol::ContactAvatar::Blink)
    );
    assert_eq!(
        observer.add_contact(private.address.clone()).await.unwrap(),
        private
    );
    assert_eq!(
        home.add_contact("hid@home".parse().unwrap()).await,
        Err(ContactError::Unavailable)
    );
    assert_eq!(
        home.add_contact("hidden@office".parse().unwrap()).await,
        Err(ContactError::WrongDaemon)
    );
    let mut stale = contact.clone();
    stale.key.bot = BotId::from_u128(42);
    assert_eq!(
        office.contact_thread(contact).await,
        Err(ContactError::WrongDaemon)
    );
    assert_eq!(
        home.contact_thread(&stale).await,
        Err(ContactError::Unavailable)
    );
    assert_eq!(
        observer.contact_thread(contact).await,
        Err(ContactError::Forbidden)
    );
    assert_eq!(
        client(&servers[0].0).await.contacts().await,
        Err(ContactError::Unbound)
    );
    let thread = home.contact_thread(contact).await.unwrap();
    for c in [&home, &observer] {
        let mut shell = c.subscribe_shell();
        let view = shell.wait_for(|v| v.sync == SyncState::Live).await.unwrap();
        let snapshot = &view.mirror.as_ref().unwrap().shell;
        assert!(!serde_json::to_string(snapshot).unwrap().contains("hidden"));
    }
    assert!(matches!(
        office.subscribe_contact(contact).await,
        Err(ContactError::WrongDaemon)
    ));
    verify_contact_message(&home, &observer, thread, contact).await;
    verify_contact_message(
        &home,
        &observer,
        home.contact_thread(&private).await.unwrap(),
        &private,
    )
    .await;
    check_icon_write(&home, &observer).await;
    check_directory_reload(&servers[0].0, &home, contact).await;
    verify_revoked(&servers[0].0, &home, &private).await;
    for (_, (stop, served)) in servers {
        stop.send(()).unwrap();
        served.await.unwrap();
    }
}

async fn verify_contact_message(
    home: &Client,
    observer: &Client,
    thread: ThreadId,
    contact: &botd_client::Contact,
) {
    use botd_client::{CommandError, protocol::ErrorCode};

    let turn = TurnId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0001);
    let command = ThreadCommand::SendMessage {
        turn,
        item: ItemId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0002),
        message: UserMessage {
            text: "hello from the paired device".into(),
            attachments: vec![],
        },
    };
    assert!(matches!(
        observer
            .thread_command(thread, botd_client::command_id(), command.clone())
            .await,
        Err(CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        })
    ));
    let sent = home
        .thread_command(thread, botd_client::command_id(), command)
        .await
        .unwrap();
    assert!(matches!(sent, CommandOutcome::Accepted { .. }), "{sent:?}");
    let mut transcript = observer.subscribe_contact(contact).await.unwrap();
    tokio::time::timeout(
        PATIENCE,
        transcript.wait_for(|v| {
            v.mirror
                .as_ref()
                .and_then(|m| m.stream.thread())
                .and_then(|t| t.turn(turn))
                .is_some()
        }),
    )
    .await
    .unwrap()
    .unwrap();
}

async fn check_directory_reload(server: &Home, client: &Client, old: &botd_client::Contact) {
    let mut admin = client.subscribe_management();
    let owners = admin.wait_for(|v| v.sync == SyncState::Live).await.unwrap();
    assert_eq!(owners.mirror.as_ref().unwrap().shell.bots.len(), 2);
    drop(owners);
    let mut live = client.subscribe_shell();
    drop(live.wait_for(|v| v.sync == SyncState::Live).await.unwrap());
    let missing = client
        .capture(
            botd_client::command_id(),
            botd_client::NewCapture {
                text: "test".into(),
                bot: Some("missing".parse().unwrap()),
                project: None,
            },
        )
        .await
        .unwrap_err();
    assert!(!missing.to_string().contains("hidden"));
    let local = crate::client(server).await;
    let rows = local.session_contacts(None).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name.as_str(), "chief");
    let path = server.paths().path(Location::Bots).join("chief.toml");
    std::fs::write(
        &path,
        "instructions='same'\ncontact='private'\navatar='bounce'",
    )
    .unwrap();
    tokio::time::timeout(PATIENCE, async {
        while !client.contacts().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let refreshed = client.add_contact(old.address.clone()).await.unwrap();
    assert_eq!(refreshed.key, old.key);
    assert_eq!(refreshed.address, old.address);
    assert_eq!(
        refreshed.avatar,
        Some(botd_client::protocol::ContactAvatar::Bounce)
    );
    client.contact_thread(old).await.unwrap();
    assert!(
        client
            .describe_server()
            .await
            .unwrap()
            .default_bot
            .is_none()
    );
    std::fs::write(
        server.paths().path(Location::Bots).join("later.toml"),
        "instructions='added'",
    )
    .unwrap();
    std::fs::write(
        &path,
        "id='0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7'\ninstructions='new'\ncontact='public'",
    )
    .unwrap();
    tokio::time::timeout(PATIENCE, async {
        while !client
            .contacts()
            .await
            .unwrap()
            .iter()
            .any(|c| c.key != old.key)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert!(client.contact_thread(old).await.is_err());
    let view = live.view();
    let shell = &view.mirror.as_ref().unwrap().shell;
    assert_eq!(shell.bots.len(), 0);
    assert!(!serde_json::to_string(shell).unwrap().contains("later"));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "set BOTD_LEGACY_BIN to a daemon before list_contacts"]
async fn older_daemon_has_no_directory_fallback() {
    use botd_client::ContactError;
    let home = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    home.write_config(&format!(
        "[server]\nname='legacy'\nlisten=['127.0.0.1:{port}']\n[memory]\nserver='off'"
    ));
    let mut daemon = tokio::process::Command::new(std::env::var_os("BOTD_LEGACY_BIN").unwrap())
        .arg("serve")
        .env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap())
        .current_dir(home.path())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(PATIENCE, async {
        while !home.paths().path(Location::Socket).exists() {
            assert!(daemon.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let device = paired_client(&home, "operator", false).await;
    assert_eq!(device.contacts().await, Err(ContactError::Unsupported));
    assert_eq!(
        device.add_contact("chief@legacy".parse().unwrap()).await,
        Err(ContactError::Unsupported)
    );
    assert!(matches!(
        device
            .read_bot_settings(botd_client::domain::BotId::from_u128(7))
            .await,
        Err(botd_client::CommandError::Server {
            code: botd_client::protocol::ErrorCode::UnknownMethod,
            ..
        })
    ));
    assert_eq!(device.describe_server().await.unwrap().name, "legacy");
    daemon.kill().await.unwrap();
}

async fn verify_revoked(server: &Home, home: &Client, private: &botd_client::Contact) {
    let admin = client(server).await;
    let device = home
        .list_devices()
        .await
        .unwrap()
        .into_iter()
        .find(|d| d.device.as_str() == "operator")
        .unwrap();
    assert!(admin.revoke_device(device.device).await.unwrap() > 0);
    tokio::time::timeout(PATIENCE, async {
        while home.contacts().await.is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(home.contact_thread(private).await.is_err());
}

async fn observer_cannot_administer(observer: &Client) {
    let mut denied = observer.subscribe_management();
    let failure = tokio::time::timeout(
        PATIENCE,
        denied.wait_for(|v| matches!(v.sync, SyncState::Failed(_))),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(failure.mirror.is_none());
    drop(failure);
}

async fn check_icon_write(operator: &Client, observer: &Client) {
    use botd_client::{
        CommandError,
        domain::{ConfigChange, ConfigFile, ConfigOutcome},
        protocol::{ContactAvatar, ErrorCode},
    };
    let edit = ConfigChange::Set {
        file: ConfigFile::Bot {
            name: "chief".parse().unwrap(),
        },
        key: "avatar".into(),
        value: "blink".into(),
    };
    assert!(matches!(
        observer.configure(edit.clone()).await,
        Err(CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        })
    ));
    assert!(matches!(
        operator.configure(edit.clone()).await.unwrap(),
        ConfigOutcome::Changed { .. }
    ));
    assert_eq!(
        operator.configure(edit).await.unwrap(),
        ConfigOutcome::Unchanged
    );
    tokio::time::timeout(PATIENCE, async {
        while operator.contacts().await.unwrap()[0].avatar != Some(ContactAvatar::Blink) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
}

fn write_contact_bots(home: &Home) {
    let bots = home.paths().path(Location::Bots);
    std::fs::create_dir_all(&bots).unwrap();
    std::fs::write(
        bots.join("chief.toml"),
        "instructions='hi'\ncontact='public'\navatar='orbit'\navatar_still='avatars/poster.png'",
    )
    .unwrap();
    std::fs::write(
        bots.join("hidden.toml"),
        "instructions='private'\navatar='blink'\navatar_still='avatars/confidential.png'",
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn internal_reload_blocks_the_saved_thread_locally_and_on_paired_devices() {
    use botd_client::ContactError;
    let server = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    server.write_config(&format!(
        "[server]\nname='home'\nlisten=['127.0.0.1:{port}']\n"
    ));
    let bots = server.paths().path(Location::Bots);
    std::fs::create_dir_all(&bots).unwrap();
    let path = bots.join("chief.toml");
    std::fs::write(
        &path,
        "instructions='hello'\ncontact='public'\navatar='orbit'",
    )
    .unwrap();
    let (stop, runner) = serve(&server).await;
    let local = client(&server).await;
    let remote = paired_client(&server, "operator", true).await;
    let observer = paired_client(&server, "observer", true).await;
    let old = remote.contacts().await.unwrap().pop().unwrap();
    let saved = remote.contact_thread(&old).await.unwrap();
    std::fs::write(&path,"instructions='bot only'\ncontact='internal'\ninternal_senders=['0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7']").unwrap();
    tokio::time::timeout(PATIENCE, async {
        while !remote.contacts().await.unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    for reader in [&remote, &observer] {
        assert_eq!(
            reader.add_contact(old.address.clone()).await,
            Err(ContactError::Unavailable)
        );
        assert_eq!(reader.contacts().await.unwrap().len(), 0);
        assert!(
            reader
                .describe_server()
                .await
                .unwrap()
                .default_bot
                .is_none()
        );
    }
    assert_eq!(
        remote.contact_thread(&old).await,
        Err(ContactError::Unavailable)
    );
    for operator in [&local, &remote] {
        assert_eq!(
            operator
                .session_contacts(Some(&old.address))
                .await
                .unwrap()
                .len(),
            0
        );
        let mut admin = operator.subscribe_management();
        let view = admin.wait_for(|v| v.sync == SyncState::Live).await.unwrap();
        assert_eq!(view.mirror.as_ref().unwrap().shell.bots.len(), 1);
        drop(view);
        internal_human_send_denied(operator, saved).await;
    }
    observer_cannot_administer(&observer).await;
    stop.send(()).unwrap();
    runner.await.unwrap();
}

async fn internal_human_send_denied(operator: &Client, saved: ThreadId) {
    use botd_client::{CommandError, domain::Rejection, protocol::ErrorCode};
    let command = ThreadCommand::SendMessage {
        turn: TurnId::from_u128(7),
        item: ItemId::from_u128(9),
        message: UserMessage {
            text: "no delivery".into(),
            attachments: vec![],
        },
    };
    assert!(matches!(
        operator
            .thread_command(saved, botd_client::command_id(), command)
            .await
            .unwrap(),
        CommandOutcome::Rejected {
            rejection: Rejection::NotCreated
        }
    ));
    for bot in [None, Some("chief".parse().unwrap())] {
        let capture = botd_client::NewCapture {
            text: "no delivery".into(),
            bot: bot.clone(),
            project: None,
        };
        assert!(matches!(
            operator.capture(botd_client::command_id(), capture).await,
            Err(CommandError::Server {
                code: ErrorCode::NoSuchBot,
                ..
            })
        ));
        let task = botd_client::NewTask {
            prompt: "no delivery".into(),
            bot,
            project: None,
            title: None,
            after: vec![],
        };
        assert!(matches!(
            operator.submit_task(botd_client::command_id(), task).await,
            Err(CommandError::Server {
                code: ErrorCode::NoSuchBot,
                ..
            })
        ));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn conditional_bot_form_is_bound_to_the_connection_bot_and_whole_file() {
    use botd_client::{
        CommandError,
        protocol::{BotSettingEdit::*, ErrorCode},
    };
    let server = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    server.write_config(&format!(
        "[server]\nname='home'\nlisten=['127.0.0.1:{port}']\n"
    ));
    write_contact_bots(&server);
    let path = server.paths().path(Location::Bots).join("chief.toml");
    let original = "# keep this\ninstructions='private text'\ncontact='public'\navatar_still='avatars/poster.png'\n[access]\nescalate=false # unchanged\n";
    std::fs::write(&path, original).unwrap();
    let (stop, runner) = serve(&server).await;
    let local = client(&server).await;
    let remote = paired_client(&server, "operator", false).await;
    let observer = paired_client(&server, "observer", false).await;
    let bot = remote.contacts().await.unwrap().pop().unwrap().key.bot;
    let form = remote.read_bot_settings(bot).await.unwrap();
    assert_eq!(form.description, None);
    assert!(!format!("{form:?}").contains("poster"));
    assert!(!format!("{form:?}").contains("private text"));
    assert!(matches!(
        observer.read_bot_settings(bot).await,
        Err(CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        })
    ));
    assert!(matches!(
        observer
            .save_bot_settings(&form, vec![ClearDescription])
            .await,
        Err(CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        })
    ));
    assert!(matches!(
        local.save_bot_settings(&form, vec![ClearDescription]).await,
        Err(CommandError::Server {
            code: ErrorCode::ConfigConflict,
            ..
        })
    ));
    let stale = local.read_bot_settings(bot).await.unwrap();
    let value = "  \"quoted\"\ncontact='internal'  ".to_owned();
    remote
        .save_bot_settings(
            &form,
            vec![SetDescription {
                value: value.clone(),
            }],
        )
        .await
        .unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    for line in original.lines() {
        assert!(saved.lines().any(|l| l == line), "{line} missing");
    }
    assert!(matches!(
        local
            .save_bot_settings(&stale, vec![ClearDescription])
            .await,
        Err(CommandError::Server {
            code: ErrorCode::ConfigConflict,
            ..
        })
    ));
    assert!(matches!(
        remote
            .save_bot_settings(&form, vec![ClearDescription])
            .await,
        Err(CommandError::Server {
            code: ErrorCode::ConfigConflict,
            ..
        })
    ));
    let current = remote.read_bot_settings(bot).await.unwrap();
    assert_eq!(current.description.as_ref(), Some(&value));
    let concurrent = format!("# other writer\n{saved}");
    std::fs::write(&path, &concurrent).unwrap();
    assert!(matches!(
        remote
            .save_bot_settings(&current, vec![SetDescription { value }])
            .await,
        Err(CommandError::Server {
            code: ErrorCode::ConfigConflict,
            ..
        })
    ));
    verify_form_rejections(&remote, bot, &path, &concurrent, original).await;
    stop.send(()).unwrap();
    runner.await.unwrap();
}

async fn verify_form_rejections(
    remote: &Client,
    bot: botd_client::domain::BotId,
    path: &Path,
    concurrent: &str,
    original: &str,
) {
    use botd_client::{
        CommandError,
        protocol::{BotSettingEdit::*, ErrorCode},
    };
    let mut wrong = remote.read_bot_settings(bot).await.unwrap();
    wrong.bot = botd_client::domain::BotId::from_u128(3);
    assert!(matches!(
        remote
            .save_bot_settings(&wrong, vec![ClearDescription])
            .await,
        Err(CommandError::Server {
            code: ErrorCode::ConfigConflict,
            ..
        })
    ));
    let batch = remote.read_bot_settings(bot).await.unwrap();
    assert!(matches!(
        remote
            .save_bot_settings(&batch, vec![ClearDescription, ClearDescription])
            .await,
        Err(CommandError::Server {
            code: ErrorCode::InvalidConfig,
            ..
        })
    ));
    assert_eq!(std::fs::read_to_string(path).unwrap(), concurrent);
    let last = remote.read_bot_settings(bot).await.unwrap();
    remote
        .save_bot_settings(&last, vec![ClearDescription])
        .await
        .unwrap();
    assert_eq!(
        remote.read_bot_settings(bot).await.unwrap().description,
        None
    );
    let unknown = format!("future_key='untouched'\n{original}");
    std::fs::write(path, &unknown).unwrap();
    assert!(remote.read_bot_settings(bot).await.is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), unknown);
}

#[tokio::test(flavor = "multi_thread")]
async fn conditional_avatar_preserves_the_poster_and_private_visibility() {
    use botd_client::{
        CommandError,
        protocol::{BotSettingEdit::*, ContactAvatar, ErrorCode},
    };
    let server = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    server.write_config(&format!(
        "[server]\nname='home'\nlisten=['127.0.0.1:{port}']\n"
    ));
    write_contact_bots(&server);
    let path = server.paths().path(Location::Bots).join("hidden.toml");
    let original = std::fs::read_to_string(&path).unwrap();
    let (stop, runner) = serve(&server).await;
    let operator = paired_client(&server, "operator", false).await;
    let observer = paired_client(&server, "observer", false).await;
    let address: botd_client::domain::Address = "hidden@home".parse().unwrap();
    let bot = operator.add_contact(address.clone()).await.unwrap().key.bot;
    let form = operator.read_bot_settings(bot).await.unwrap();
    let control = form.avatar.as_ref().unwrap();
    assert_eq!(control.value.as_deref(), Some("blink"));
    assert_eq!(control.choices, botd_config::value::Avatar::ALL);
    assert!(!format!("{form:?}").contains("confidential"));
    assert!(matches!(
        observer.save_bot_settings(&form, vec![ClearAvatar]).await,
        Err(CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        })
    ));
    reject_invalid_avatars(&operator, bot).await;
    let current = operator.read_bot_settings(bot).await.unwrap();
    assert!(
        operator
            .save_bot_settings(&current, vec![ClearAvatar, ClearAvatar])
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    let current = operator.read_bot_settings(bot).await.unwrap();
    operator
        .save_bot_settings(
            &current,
            vec![SetAvatar {
                value: "bounce".into(),
            }],
        )
        .await
        .unwrap();
    tokio::time::timeout(PATIENCE, async {
        while observer.add_contact(address.clone()).await.unwrap().avatar
            != Some(ContactAvatar::Bounce)
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        observer
            .contacts()
            .await
            .unwrap()
            .iter()
            .all(|c| c.key.bot != bot)
    );
    let current = operator.read_bot_settings(bot).await.unwrap();
    assert_eq!(
        current.avatar.as_ref().unwrap().value.as_deref(),
        Some("bounce")
    );
    operator
        .save_bot_settings(&current, vec![ClearAvatar])
        .await
        .unwrap();
    let cleared = operator.read_bot_settings(bot).await.unwrap();
    assert_eq!(cleared.avatar.unwrap().value, None);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains("avatar_still='avatars/confidential.png'"));
    assert!(saved.contains("instructions='private'"));
    stop.send(()).unwrap();
    runner.await.unwrap();
}

async fn reject_invalid_avatars(operator: &Client, bot: botd_client::domain::BotId) {
    use botd_client::{
        CommandError,
        protocol::{BotSettingEdit::SetAvatar, ErrorCode},
    };
    for value in [
        "",
        "avatars/test.png",
        "https://example.invalid/a",
        "future",
    ] {
        let current = operator.read_bot_settings(bot).await.unwrap();
        let result = operator
            .save_bot_settings(
                &current,
                vec![SetAvatar {
                    value: value.into(),
                }],
            )
            .await;
        assert!(matches!(
            result,
            Err(CommandError::Server {
                code: ErrorCode::InvalidConfig,
                ..
            })
        ));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn atomic_bot_form_commits_only_one_complete_pair() {
    use botd_client::{
        CommandError,
        protocol::{BotSettingEdit::*, ErrorCode},
    };
    let server = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    server.write_config(&format!(
        "[server]\nname='home'\nlisten=['127.0.0.1:{port}']\n"
    ));
    write_contact_bots(&server);
    let path = server.paths().path(Location::Bots).join("chief.toml");
    let initial = "# retained\ncontact='public'\ninstructions='unchanged'\navatar_still='avatars/poster.png'\n[access]\nescalate=false # retain\n";
    std::fs::write(&path, initial).unwrap();
    let (stop, runner) = serve(&server).await;
    let local = client(&server).await;
    let owner = paired_client(&server, "operator", false).await;
    let observer = paired_client(&server, "observer", false).await;
    let bot = owner.contacts().await.unwrap().pop().unwrap().key.bot;
    let form = owner.read_bot_settings(bot).await.unwrap();
    assert!(form.atomic_description_avatar);
    let both = || paired_changes("alpha", "blink");
    assert!(matches!(
        observer.save_bot_settings(&form, both()).await,
        Err(CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        })
    ));
    let mut old = form.clone();
    old.atomic_description_avatar = false;
    assert_eq!(
        owner.save_bot_settings(&old, both()).await,
        Err(CommandError::UnsupportedBatch)
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);
    let other = local.read_bot_settings(bot).await.unwrap();
    let reverse = paired_changes("beta", "orbit").into_iter().rev().collect();
    let (a, b) = tokio::join!(
        owner.save_bot_settings(&form, both()),
        local.save_bot_settings(&other, reverse)
    );
    let conflict = |r| {
        matches!(
            r,
            Err(CommandError::Server {
                code: ErrorCode::ConfigConflict,
                ..
            })
        )
    };
    let expected = if a.is_ok() {
        assert!(conflict(b));
        ("alpha", "blink")
    } else {
        assert!(conflict(a));
        b.unwrap();
        ("beta", "orbit")
    };
    let fresh = owner.read_bot_settings(bot).await.unwrap();
    assert_eq!(fresh.description.as_deref(), Some(expected.0));
    assert_eq!(
        fresh.avatar.as_ref().unwrap().value.as_deref(),
        Some(expected.1)
    );
    let saved = std::fs::read_to_string(&path).unwrap();
    for line in initial.lines() {
        assert!(saved.lines().any(|l| l == line));
    }
    reject_partial_forms(&owner, bot, &path, &saved).await;
    let clear = owner.read_bot_settings(bot).await.unwrap();
    owner
        .save_bot_settings(&clear, vec![ClearAvatar, ClearDescription])
        .await
        .unwrap();
    let empty = owner.read_bot_settings(bot).await.unwrap();
    assert_eq!(empty.description, None);
    assert_eq!(empty.avatar.unwrap().value, None);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);
    stop.send(()).unwrap();
    runner.await.unwrap();
}

async fn reject_partial_forms(
    owner: &Client,
    bot: botd_client::domain::BotId,
    path: &Path,
    saved: &str,
) {
    use botd_client::{
        CommandError,
        protocol::{BotSettingEdit::*, ErrorCode},
    };
    for edits in [
        vec![
            ClearDescription,
            SetAvatar {
                value: "unknown".into(),
            },
        ],
        vec![
            ClearAvatar,
            SetDescription {
                value: "x".repeat(8001),
            },
        ],
        vec![
            ClearAvatar,
            ClearDescription,
            SetDescription {
                value: "wrong".into(),
            },
        ],
        vec![],
    ] {
        let form = owner.read_bot_settings(bot).await.unwrap();
        assert!(matches!(
            owner.save_bot_settings(&form, edits).await,
            Err(CommandError::Server {
                code: ErrorCode::InvalidConfig,
                ..
            })
        ));
        assert_eq!(std::fs::read_to_string(path).unwrap(), saved);
    }
    let form = owner.read_bot_settings(bot).await.unwrap();
    let future = format!("future_flag=true\n{saved}");
    std::fs::write(path, &future).unwrap();
    assert!(matches!(
        owner
            .save_bot_settings(&form, vec![ClearDescription, ClearAvatar])
            .await,
        Err(CommandError::Server {
            code: ErrorCode::ConfigConflict,
            ..
        })
    ));
    assert!(owner.read_bot_settings(bot).await.is_err());
    assert_eq!(std::fs::read_to_string(path).unwrap(), future);
    std::fs::write(path, saved).unwrap();
}

fn paired_changes(description: &str, avatar: &str) -> Vec<botd_client::protocol::BotSettingEdit> {
    use botd_client::protocol::BotSettingEdit::*;
    vec![
        SetDescription {
            value: description.into(),
        },
        SetAvatar {
            value: avatar.into(),
        },
    ]
}

#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)]
#[ignore = "set BOTD_SINGLE_FORM_BIN to a description and avatar server before atomic saves"]
async fn single_field_server_never_receives_a_split_save() {
    use botd_client::{CommandError, protocol::BotSettingEdit::ClearAvatar};
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new();
    home.write_config(
        "[server]\nname='home'\n[memory]\nserver='off'\n[profiles.fake]\nharness='claude'\n",
    );
    write_contact_bots(&home);
    let file = home.paths().path(Location::Bots).join("chief.toml");
    let before = std::fs::read_to_string(&file).unwrap();
    let fake = home.path().join("claude");
    std::fs::write(&fake, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut daemon =
        tokio::process::Command::new(std::env::var_os("BOTD_SINGLE_FORM_BIN").unwrap())
            .arg("serve")
            .env_clear()
            .envs(home.vars())
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    home.path().display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .current_dir(home.path())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
    tokio::time::timeout(PATIENCE, async {
        while !home.paths().path(Location::Socket).exists() {
            assert!(daemon.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let owner = client(&home).await;
    let mut admin = owner.subscribe_management();
    let view = admin.wait_for(|v| v.sync == SyncState::Live).await.unwrap();
    let bot = view
        .mirror
        .as_ref()
        .unwrap()
        .shell
        .bots
        .iter()
        .find(|b| b.name == "chief")
        .unwrap()
        .id;
    drop(view);
    let form = owner.read_bot_settings(bot).await.unwrap();
    assert!(form.avatar.is_some() && !form.atomic_description_avatar);
    assert!(matches!(
        owner
            .preview_bot_model(&form, botd_client::protocol::ModelPreviewChoice::Inherit)
            .await,
        Err(CommandError::Server {
            code: botd_client::protocol::ErrorCode::UnknownMethod,
            ..
        })
    ));
    assert_eq!(
        owner
            .save_bot_settings(&form, paired_changes("never", "bounce"))
            .await,
        Err(CommandError::UnsupportedBatch)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    // The same one-use revision still works, so the refusal was local.
    owner
        .save_bot_settings(&form, vec![ClearAvatar])
        .await
        .unwrap();
    daemon.kill().await.unwrap();
}

/// Only registered profiles are candidates. Registration and reading a form
/// must never turn into a request to the configured provider.
#[tokio::test(flavor = "multi_thread")]
#[cfg(unix)]
async fn editor_model_registration_is_offline_and_excludes_unavailable_profiles() {
    let home = Home::new();
    let sentinel = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    sentinel.set_nonblocking(true).unwrap();
    let url = format!("http://{}/v1", sentinel.local_addr().unwrap());
    home.write_config(&format!(
        "[memory]\nserver='off'\n[profiles.claude]\nenabled=false\n\
         [providers.local]\napi='openai'\nbase_url='{url}'\n\
         [providers.unavailable]\napi='openai'\nbase_url='{url}'\nkey_file='~/absent'\n\
         [profiles.primary]\nharness='botd'\nprovider='local'\n\
         [profiles.disabled]\nharness='botd'\nprovider='local'\nenabled=false\n\
         [profiles.missing]\nharness='botd'\nprovider='unavailable'\n"
    ));
    let bots = home.paths().path(Location::Bots);
    std::fs::create_dir_all(&bots).unwrap();
    let path = bots.join("chief.toml");
    let original =
        "instructions='fixture'\nmodel='primary/uncatalogued'\nmodel_options={future=true}\n";
    std::fs::write(&path, original).unwrap();
    let mut daemon = tokio::process::Command::new(env!("CARGO_BIN_EXE_botd"))
        .arg("serve")
        .env_clear()
        .envs(home.vars())
        .env("PATH", std::env::var_os("PATH").unwrap())
        .current_dir(home.path())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::timeout(PATIENCE, async {
        while !home.paths().path(Location::Socket).exists() {
            assert!(daemon.try_wait().unwrap().is_none());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let owner = client(&home).await;
    let info = owner.describe_server().await.unwrap();
    assert_eq!(info.profiles.len(), 1);
    assert_eq!(info.profiles[0].profile.0, "primary");
    let mut shell = owner.subscribe_shell();
    let view = tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| {
            v.mirror
                .as_ref()
                .is_some_and(|m| m.shell.bots.iter().any(|b| b.standing_thread.is_some()))
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let snapshot = &view.mirror.as_ref().unwrap().shell;
    let chief = snapshot.bots.iter().find(|b| b.name == "chief").unwrap();
    let active = snapshot.thread(chief.standing_thread.unwrap()).unwrap();
    assert_eq!(active.model.model.0, "uncatalogued");
    assert_eq!(active.model.options["future"], "true");
    let bot = chief.id;
    drop(view);
    let form = owner.read_bot_settings(bot).await.unwrap();
    assert!(
        !owner
            .preview_bot_model(
                &form,
                botd_client::protocol::ModelPreviewChoice::Select {
                    model: "primary/another-uncatalogued".into(),
                }
            )
            .await
            .unwrap()
    );
    let status = home.botd(&["status"]);
    assert!(status.status.success(), "{}", text(&status).1);
    assert!(text(&status).0.contains("primary"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    daemon.kill().await.unwrap();
    assert_eq!(
        sentinel.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn model_preview_requires_a_current_identified_operator_and_file() {
    use botd_client::{
        CommandError,
        protocol::{ErrorCode, ModelPreviewChoice::OptionsOnly},
    };
    let server = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    server.write_config(&format!(
        "[server]\nname='home'\nlisten=['127.0.0.1:{port}']\n"
    ));
    write_contact_bots(&server);
    let (stop, runner) = serve(&server).await;
    let local = client(&server).await;
    let remote = paired_client(&server, "operator", false).await;
    let observer = paired_client(&server, "observer", false).await;
    let bot = remote.contacts().await.unwrap().pop().unwrap().key.bot;
    let form = remote.read_bot_settings(bot).await.unwrap();
    let path = server.paths().path(Location::Bots).join("chief.toml");
    let before = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        remote.preview_bot_model(&form, OptionsOnly).await,
        Ok(false)
    );
    assert!(matches!(
        observer.preview_bot_model(&form, OptionsOnly).await,
        Err(CommandError::Server {
            code: ErrorCode::Forbidden,
            ..
        })
    ));
    let conflict = |r| {
        matches!(
            r,
            Err(CommandError::Server {
                code: ErrorCode::ConfigConflict,
                ..
            })
        )
    };
    assert!(conflict(local.preview_bot_model(&form, OptionsOnly).await));
    let mut wrong = form.clone();
    wrong.bot = botd_client::domain::BotId::from_u128(42);
    assert!(conflict(
        remote.preview_bot_model(&wrong, OptionsOnly).await
    ));
    let fresh = remote.read_bot_settings(bot).await.unwrap();
    assert!(conflict(remote.preview_bot_model(&form, OptionsOnly).await));
    let changed = format!("# hidden change\n{before}");
    std::fs::write(&path, &changed).unwrap();
    assert!(conflict(
        remote.preview_bot_model(&fresh, OptionsOnly).await
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
    let current = remote.read_bot_settings(bot).await.unwrap();
    let contact = remote.contacts().await.unwrap().pop().unwrap();
    verify_revoked(&server, &remote, &contact).await;
    assert!(
        remote
            .preview_bot_model(&current, OptionsOnly)
            .await
            .is_err()
    );
    stop.send(()).unwrap();
    runner.await.unwrap();
}

async fn interrupt_pending(
    operator: &Client,
    id: ThreadId,
    mirror: &mut botd_client::Subscription<ThreadMirror>,
) -> (
    botd_client::domain::RequestId,
    botd_client::domain::NativeBinding,
) {
    use botd_client::domain::{RequestResolution, TurnOutcome};
    let pending = tokio::time::timeout(
        PATIENCE,
        mirror.wait_for(|v| phase(v) == Some(TurnPhase::WaitingOnUser)),
    )
    .await
    .unwrap()
    .unwrap();
    let thread = pending.mirror.as_ref().unwrap().stream.thread().unwrap();
    let turn = thread.turns()[0].id();
    let request = thread.requests()[0].id();
    let original = thread.native_thread().unwrap().clone();
    drop(pending);

    assert!(matches!(
        operator
            .thread_command(
                id,
                botd_client::command_id(),
                ThreadCommand::Interrupt { turn }
            )
            .await
            .unwrap(),
        CommandOutcome::Accepted { .. }
    ));
    let ended = tokio::time::timeout(
        PATIENCE,
        mirror.wait_for(|v| phase(v) == Some(TurnPhase::Interrupted)),
    )
    .await
    .unwrap()
    .unwrap();
    let thread = ended.mirror.as_ref().unwrap().stream.thread().unwrap();
    assert_eq!(
        thread.turn(turn).unwrap().outcome(),
        Some(&TurnOutcome::Interrupted)
    );
    assert_eq!(
        thread.request(request).unwrap().resolution(),
        Some(&RequestResolution::Expired)
    );
    drop(ended);

    (request, original)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_expires_a_pending_decision_before_the_next_prompt() {
    use botd_client::domain::{Rejection, RequestAnswer, TurnOutcome};

    let home = Home::new();
    home.write_config("[memory]\nserver = \"off\"\n");
    let script = "started\nask first\nsay unexpected\ncomplete\n---\nstarted\nask second\nsay recovered\ncomplete";
    let (stop, served) = serve_with(&home, script, botd_server::HEARTBEAT).await;
    let created = home.botd(&["new", "--project", home.path().to_str().unwrap(), "one"]);
    assert!(created.status.success(), "{}", text(&created).1);
    let id: ThreadId = text(&created).0.trim().parse().unwrap();
    let operator = client(&home).await;
    let mut mirror = operator.subscribe_thread(id);
    let (request, original) = interrupt_pending(&operator, id, &mut mirror).await;
    let send = async |command| {
        operator
            .thread_command(id, botd_client::command_id(), command)
            .await
            .unwrap()
    };
    let next = TurnId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0011);
    let command = ThreadCommand::SendMessage {
        turn: next,
        item: ItemId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0012),
        message: UserMessage {
            text: "two".into(),
            attachments: vec![],
        },
    };
    assert!(matches!(
        send(command).await,
        CommandOutcome::Accepted { .. }
    ));
    let wait = |v: &View<ThreadMirror>| {
        v.mirror
            .as_ref()
            .and_then(|m| m.stream.thread())
            .and_then(|t| t.turn(next))
            .map(botd_client::domain::Turn::phase)
    };
    let second = tokio::time::timeout(
        PATIENCE,
        mirror.wait_for(|v| wait(v) == Some(TurnPhase::WaitingOnUser)),
    )
    .await
    .unwrap()
    .unwrap();
    let current = second
        .mirror
        .as_ref()
        .unwrap()
        .stream
        .thread()
        .unwrap()
        .requests()[1]
        .id();
    assert_ne!(request, current);
    drop(second);
    let late = send(ThreadCommand::AnswerRequest {
        request,
        answer: RequestAnswer::Choose {
            option: "allow".into(),
        },
    })
    .await;
    assert_eq!(
        late,
        CommandOutcome::Rejected {
            rejection: Rejection::RequestNotOpen { request }
        }
    );
    let denied = home.botd(&["decide", &current.to_string(), "deny"]);
    assert!(denied.status.success(), "{}", text(&denied).1);
    let finished = tokio::time::timeout(
        PATIENCE,
        mirror.wait_for(|v| wait(v) == Some(TurnPhase::Completed)),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(said(&finished), ["recovered"]);
    let thread = finished.mirror.as_ref().unwrap().stream.thread().unwrap();
    assert_eq!(thread.native_thread(), Some(&original));
    assert_eq!(
        thread.turn(next).unwrap().outcome(),
        Some(&TurnOutcome::Completed)
    );
    drop(finished);
    let log = std::fs::read_to_string(home.path().join("fake.log")).unwrap();
    let replies = log
        .lines()
        .filter(|line| line.starts_with("answer "))
        .collect::<Vec<_>>();
    assert_eq!(replies, ["answer r2 deny"]);
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn inspect_session_separates_settings_from_adapter_claims() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let new = home.botd(&["new", "--project", home.path().to_str().unwrap(), "hello"]);
    assert!(new.status.success(), "{}", text(&new).1);
    let id = text(&new).0.trim().to_owned();
    let report = home.botd(&["sessions", "--inspect", &id]);
    assert!(report.status.success(), "{}", text(&report).1);
    let data: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
    let listed = home.botd(&["sessions", "--json"]);
    let rows: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    for field in ["id", "profile", "model", "permission_mode", "tools"] {
        assert_eq!(data["recorded"][field], rows[0][field], "{field}");
    }
    assert_eq!(
        data["adapter"]["advertised"],
        serde_json::json!(FakeDriver::capabilities())
    );
    assert!(
        data["effective"]["unavailable"]
            .as_str()
            .unwrap()
            .contains("negotiation")
    );
    let prefix = home.botd(&["sessions", "--inspect", &id[..8]]);
    assert!(prefix.status.success(), "{}", text(&prefix).1);
    let short: serde_json::Value = serde_json::from_slice(&prefix.stdout).unwrap();
    assert_eq!(short["recorded"]["id"], id);
    let empty = home.botd(&["sessions", "--inspect", ""]);
    assert!(
        !empty.status.success(),
        "an empty selector must not choose a session"
    );
    let missing = home.botd(&["sessions", "--inspect", "missing"]);
    assert!(!missing.status.success());
    assert!(text(&missing).1.contains("no session"));
    assert!(
        !home
            .botd(&["sessions", "--inspect", &id, "--asks"])
            .status
            .success()
    );
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn inspect_tracks_pending_harness_answers_for_one_session() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let start = |message: &str| {
        let new = home.botd(&["new", "--project", home.path().to_str().unwrap(), message]);
        assert!(new.status.success(), "{}", text(&new).1);
        text(&new).0.trim().to_owned()
    };
    let first = start("one");
    let other = start("two");
    let client = client(&home).await;
    let mut shell = client.subscribe_shell();
    let view = tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| {
            v.mirror
                .as_ref()
                .is_some_and(|m| m.shell.decisions.len() == 2)
        }),
    )
    .await
    .unwrap()
    .unwrap();
    let request = view
        .mirror
        .as_ref()
        .unwrap()
        .shell
        .decisions
        .iter()
        .find(|d| d.thread.to_string() == first)
        .unwrap()
        .request
        .to_string();
    drop(view);
    let inspect = |id: &str| {
        let out = home.botd(&["sessions", "--inspect", id]);
        assert!(out.status.success(), "{}", text(&out).1);
        let data: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        data["client"]["answer_approval"].clone()
    };
    let offered = inspect(&first);
    assert_eq!(offered["requests"], serde_json::json!([request]));
    assert_eq!(offered["command"], "botd decide <request> <answer>");
    assert_ne!(inspect(&other)["requests"], offered["requests"]);
    let denied = home.botd(&["decide", &request, "deny"]);
    assert!(denied.status.success(), "{}", text(&denied).1);
    assert_eq!(
        inspect(&first)["unavailable"],
        "no pending harness approval"
    );
    assert_eq!(inspect(&other)["requests"].as_array().unwrap().len(), 1);
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resume_and_search_keep_the_selected_session_across_restart() {
    let home = Home::new();
    home.write_config("[memory]\nserver = \"off\"\n");
    let (stop, served) = serve_with(
        &home,
        "started\nsay Orchard reply\ncomplete",
        botd_server::HEARTBEAT,
    )
    .await;
    let run = |args: &[&str]| {
        let result = home.botd(args);
        let (out, err) = text(&result);
        assert!(result.status.success(), "{args:?} {err}");
        out.trim().to_owned()
    };
    let new = |name: &str| {
        let folder = home.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        run(&[
            "new",
            "--project",
            folder.to_str().unwrap(),
            "--title",
            name,
        ])
    };
    let resume = |id: &str, prompt: &str| run(&["ask", "--mode", "once", "-r", id, prompt]);
    let first = new("project A");
    let empty = home.botd(&["ask", "--mode", "once", "--resume", "", "unintended"]);
    assert!(
        !empty.status.success(),
        "empty selector picked the only session"
    );
    assert_eq!(resume(&first, "Common Nectarine"), "Orchard reply");
    let second = new("project B");
    assert_eq!(resume(&second, "Common Apricot"), "Orchard reply");
    stop.send(()).unwrap();
    served.await.unwrap();

    let (stop, served) = serve_with(
        &home,
        "started\nsay Continued\ncomplete",
        botd_server::HEARTBEAT,
    )
    .await;
    let search = |query: &str| {
        let rows = run(&["sessions", "--grep", query, "--json"]);
        let results: Vec<serde_json::Value> = serde_json::from_str(&rows).unwrap();
        let mut ids = results
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        ids.sort();
        ids
    };
    let mut both = [first.clone(), second.clone()];
    both.sort();
    assert_eq!(search("COMMON"), both);
    assert_eq!(search("orchard"), both);
    assert_eq!(search("nectarine"), std::slice::from_ref(&first));
    assert_eq!(search("apricot"), std::slice::from_ref(&second));
    let ambiguous = &first[..1];
    assert!(second.starts_with(ambiguous));
    for (id, why) in [(ambiguous, "more than one"), ("missing", "no session")] {
        let refused = home.botd(&["ask", "-r", id, "--mode", "once", "unintended"]);
        assert!(!refused.status.success());
        assert!(text(&refused).1.contains(why), "{:?}", text(&refused));
    }
    assert_eq!(resume(&first, "first followup"), "Continued");
    // Activity indexing can trail the completed turn.
    tokio::time::timeout(PATIENCE, async {
        loop {
            let hits = search("first followup");
            if !hits.is_empty() {
                assert_eq!(hits, std::slice::from_ref(&first));
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    check_resumed_process(&home);
    // This disposable home's activity index can be pruned independently
    // of its transcript. No session should disappear with the search hit.
    run(&["log", "prune", "--before", "0s"]);
    assert_eq!(search("nectarine"), Vec::<String>::new());
    let ids: Vec<serde_json::Value> = serde_json::from_str(&run(&["sessions", "--json"])).unwrap();
    assert_eq!(ids.len(), 2);
    let client = client(&home).await;
    for (id, expected) in [
        (first, vec!["Orchard reply", "Continued"]),
        (second, vec!["Orchard reply"]),
    ] {
        let mut mirror = client.subscribe_thread(id.parse().unwrap());
        let view = tokio::time::timeout(PATIENCE, mirror.wait_for(|v| v.sync == SyncState::Live))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(said(&view), expected);
    }
    stop.send(()).unwrap();
    served.await.unwrap();
}

fn check_resumed_process(home: &Home) {
    let log = std::fs::read_to_string(home.path().join("fake.log")).unwrap();
    let first_pid = log
        .lines()
        .find_map(|line| line.strip_prefix("pid "))
        .unwrap();
    let resumed = log
        .lines()
        .filter_map(|line| line.strip_prefix("ensure_thread fake-"))
        .collect::<Vec<_>>();
    assert_eq!(resumed, [first_pid]);
    assert_eq!(
        log.lines()
            .filter(|line| line.starts_with("start_turn "))
            .count(),
        3
    );
    assert!(!log.contains("unintended"));
}

#[tokio::test(flavor = "multi_thread")]
async fn revoked_operator_loses_both_cached_management_and_thread_views() {
    use botd_client::protocol::Role;
    let server = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    server.write_config(&format!(
        "[server]\nname='home'\nlisten=['127.0.0.1:{port}']\n"
    ));
    write_contact_bots(&server);
    let (stop, task) = serve(&server).await;
    let operator = paired_client(&server, "operator", false).await;
    let observer = paired_client(&server, "observer", false).await;
    let chief = operator.contacts().await.unwrap().pop().unwrap();
    let mut management = operator.subscribe_management();
    let mut thread = operator.subscribe_contact(&chief).await.unwrap();
    tokio::time::timeout(PATIENCE, async {
        management.reached(None).await.unwrap();
        thread.reached(None).await.unwrap();
        verify_revoked(&server, &operator, &chief).await;
        management
            .wait_for(|v| v.mirror.is_none())
            .await
            .map(drop)
            .unwrap();
        thread
            .wait_for(|v| v.mirror.is_none())
            .await
            .map(drop)
            .unwrap();
    })
    .await
    .unwrap();
    assert_eq!(operator.role(), Role::Unknown);
    assert_eq!(observer.role(), Role::Observer);
    assert_eq!(observer.contacts().await.unwrap(), vec![chief]);
    observer_cannot_administer(&observer).await;
    stop.send(()).unwrap();
    task.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn guest_pairing_allows_only_scoped_directory_discovery() {
    use botd_client::{ContactError, protocol::Role};
    use uuid::Uuid;

    let server = Home::new();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    server.write_config(&format!(
        "[server]\nname='home'\nlisten=['127.0.0.1:{port}']\n"
    ));
    let bots = server.paths().path(Location::Bots);
    std::fs::create_dir_all(&bots).unwrap();
    let public = Uuid::now_v7();
    let private = Uuid::now_v7();
    for (name, id, visibility) in [
        ("chief", public, "public"),
        ("hidden", private, "private"),
        ("other", Uuid::now_v7(), "public"),
    ] {
        std::fs::write(
            bots.join(format!("{name}.toml")),
            format!("id='{id}'\ninstructions='hello'\ncontact='{visibility}'\n"),
        )
        .unwrap();
    }
    let (stop, daemon_task) = serve(&server).await;
    let person = Uuid::now_v7().to_string();
    let expires = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        + 600_000)
        .to_string();
    let code = server.botd(&[
        "pair",
        "--role",
        "guest",
        "--person",
        &person,
        "--bot",
        &public.to_string(),
        "--bot",
        &private.to_string(),
        "--expires-at",
        &expires,
        "--json",
    ]);
    assert!(code.status.success(), "{}", text(&code).1);
    let invitation: serde_json::Value = serde_json::from_slice(&code.stdout).unwrap();
    assert_eq!(invitation["role"], "guest");
    let device = Home::new();
    let add = device.botd(&[
        "host",
        "add",
        "fixture",
        invitation["uri"].as_str().unwrap(),
        "--device",
        "visitor",
    ]);
    assert!(add.status.success() && text(&add).0.contains("guest"));
    let listed = device.botd(&["--host", "fixture", "bots", "--json"]);
    assert!(listed.status.success(), "{}", text(&listed).1);
    let entries: Vec<botd_client::protocol::ContactEntry> =
        serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id.as_uuid(), public);
    assert!(entries[0].standing_thread.is_none());
    let guest = guest_client(&device).await;
    assert_eq!(guest.role(), Role::Guest);
    let hidden = guest
        .add_contact("hidden@home".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(hidden.key.bot.as_uuid(), private);
    assert_eq!(
        guest.contact_thread(&hidden).await,
        Err(ContactError::Forbidden)
    );
    assert!(matches!(
        guest.subscribe_contact(&hidden).await,
        Err(ContactError::Forbidden)
    ));
    assert_eq!(
        guest.add_contact("other@home".parse().unwrap()).await,
        Err(ContactError::Unavailable)
    );
    assert!(guest.list_devices().await.is_err());
    guest_proposal_flow(&server, &device, &person, public);
    drop(guest);
    stop.send(()).unwrap();
    daemon_task.await.unwrap();
}

async fn guest_client(device: &Home) -> Client {
    let paths = device.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    let host = botd_client::Host::pick(&config, &paths, Some("fixture")).unwrap();
    Client::connect(ConnectOptions {
        routes: host.routes,
        autostart: None,
        name: "guest".into(),
    })
    .await
    .unwrap()
}

fn guest_proposal_flow(server: &Home, device: &Home, person: &str, bot: uuid::Uuid) {
    use std::io::Write as _;
    use std::process::Stdio;

    let command = uuid::Uuid::now_v7().to_string();
    let bot = bot.to_string();
    let owner = |verb: &str, extra: &[&str]| {
        let mut args = vec!["devices", verb, "--command", &command];
        args.extend_from_slice(extra);
        let result = server.botd(&args);
        assert!(result.status.success(), "{}", text(&result).1);
        assert!(result.stdout.is_ascii());
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    let propose = |prompt: &[u8]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_botd"))
            .args([
                "--host",
                "fixture",
                "devices",
                "propose",
                "--command",
                &command,
                "--bot",
                &bot,
            ])
            .env_clear()
            .envs(device.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(device.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(prompt).unwrap();
        child.wait_with_output().unwrap()
    };
    let prompt = "Review this proposal.\nA second line.";
    assert!(!propose(prompt.as_bytes()).status.success());
    let grant = owner(
        "grant-proposal",
        &["--device", "visitor", "--person", person, "--bot", &bot],
    );
    assert_eq!(grant["person"], person);
    assert_eq!(grant["command"], command);
    assert_eq!(grant["bot"], bot);
    assert!(grant["prompt"].is_null());
    for _ in 0..2 {
        let result = propose(prompt.as_bytes());
        assert!(result.status.success(), "{}", text(&result).1);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap(),
            serde_json::json!({"command":command})
        );
    }
    assert!(!propose(b"different").status.success());
    let record = owner("read-proposal", &[]);
    assert_eq!(record["prompt"], prompt);
    assert!(record["submitted_at"].is_number());
    assert!(owner("revoke-proposal", &[])["revoked_at"].is_number());
    assert!(!propose(prompt.as_bytes()).status.success());
    assert_eq!(owner("read-proposal", &[])["prompt"], prompt);
}

#[tokio::test(flavor = "multi_thread")]
async fn new_selects_one_model_without_changing_the_project_defaults() {
    let home = Home::new();
    home.write_config(
        "[threads]\ndefault_model='fake/base'\ndefault_model_options={effort='medium'}\n[profiles.fake]\nharness='claude'\n",
    );
    let (stop, served) = serve(&home).await;
    let start = |args: &[&str]| {
        let new = home.botd(args);
        assert!(new.status.success(), "{}", text(&new).1);
        let report = home.botd(&["sessions", "--inspect", text(&new).0.trim()]);
        assert!(report.status.success(), "{}", text(&report).1);
        let mut data: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
        data["recorded"].take()
    };
    let changed = start(&["new", "--model", "fake/vendor/model-v2", "hello"]);
    let default = start(&["new", "hello"]);
    let same = start(&["new", "--model", "fake/base", "hello"]);
    assert_eq!(changed["profile"], "fake");
    assert_eq!(
        changed["model"],
        serde_json::json!({"model":"vendor/model-v2"})
    );
    assert_eq!(
        default["model"],
        serde_json::json!({"model":"base","options":{"effort":"medium"}})
    );
    assert_eq!(same["model"], default["model"]);
    for key in ["permission_mode", "tools"] {
        assert_eq!(changed[key], default[key]);
    }
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_model_never_starts_a_project_or_falls_back() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let client = client(&home).await;
    let list = || home.botd(&["sessions", "--json"]);
    let initial = list();
    assert!(initial.status.success());
    for name in [
        "",
        "fake",
        "/model",
        "fake/",
        "fake/ ",
        "fake/x\ny",
        "missing/model",
    ] {
        let result = home.botd(&["new", "--model", name, "hello"]);
        assert!(!result.status.success(), "{name:?}");
        let expected = if name == "missing/model" {
            "botd status"
        } else {
            "profile/model"
        };
        assert!(text(&result).1.contains(expected), "{}", text(&result).1);
    }
    assert_eq!(list().stdout, initial.stdout);
    let mut shell = client.subscribe_shell();
    let view = tokio::time::timeout(PATIENCE, shell.wait_for(|v| v.sync == SyncState::Live))
        .await
        .unwrap()
        .unwrap();
    assert!(
        view.mirror
            .as_ref()
            .unwrap()
            .shell
            .projects
            .iter()
            .all(|p| std::path::Path::new(&p.root) != home.path())
    );
    stop.send(()).unwrap();
    served.await.unwrap();
}
