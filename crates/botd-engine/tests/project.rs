//! Project commands, and threads whose sessions run in their project.

mod support;

use botd_domain::{
    CommandId, Event, ProjectCommand, ProjectEvent, ProjectStream, Rejection, TurnPhase,
};
use botd_engine::{EngineError, Outcome};
use botd_store::testing::origin;
use support::{Env, PROJECT, THREAD, create_thread, send, turn, wait_phase};

#[test]
fn fake_provider() {
    support::fake_provider();
}

const SCRIPT: &str = "
started
say hello
complete
";

fn create(root: &str) -> ProjectCommand {
    ProjectCommand::Create {
        title: "demo".to_owned(),
        root: root.to_owned(),
    }
}

async fn project(engine: &botd_engine::Engine) -> ProjectStream {
    engine.read(|r| r.load(PROJECT)).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_command_commits_once_and_reaches_subscribers() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    let mut committed = engine.subscribe();
    let id = CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0001);

    let first = engine
        .dispatch_project(PROJECT, id, origin(), create("/srv/demo"))
        .await
        .unwrap();
    let Outcome::Accepted { events } = &first else {
        panic!("{first:?}")
    };
    assert_eq!(events.end.0 - events.start.0, 1);
    let batch = committed.recv().await.unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].sequence, events.start);
    assert_eq!(
        batch[0].event,
        Event::Project {
            project: PROJECT,
            event: ProjectEvent::ProjectCreated {
                title: "demo".to_owned(),
                root: "/srv/demo".to_owned(),
            },
        }
    );
    let stored = engine
        .read(|r| {
            r.stream_events(
                botd_domain::StreamId::Project(PROJECT),
                botd_domain::StreamVersion::default(),
                10,
            )
        })
        .await
        .unwrap();
    assert_eq!(stored.as_slice(), &*batch, "published as stored");

    // Retried under its id, even as a different command: the first outcome.
    let again = engine
        .dispatch_project(PROJECT, id, origin(), ProjectCommand::Remove)
        .await
        .unwrap();
    assert_eq!(again, first);
    assert!(committed.try_recv().is_err(), "a retry publishes nothing");
    assert!(!project(&engine).await.project().unwrap().is_removed());

    // A conflicting create under a new id is rejected and changes nothing.
    let other = engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0002),
            origin(),
            create("/elsewhere"),
        )
        .await
        .unwrap();
    assert_eq!(other, Outcome::Rejected(Rejection::AlreadyExists));
    assert_eq!(
        project(&engine).await.project().unwrap().root(),
        "/srv/demo"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_project_command_under_a_derived_id_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    let derived = CommandId::from_uuid(uuid_v5());
    let refused = engine
        .dispatch_project(PROJECT, derived, origin(), create("/srv/demo"))
        .await;
    assert!(
        matches!(refused, Err(EngineError::ReservedCommandId(_))),
        "{refused:?}"
    );
    assert!(project(&engine).await.project().is_none());
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_threads_session_runs_in_its_project_folder() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let root = dir.path().join("demo");
    std::fs::create_dir(&root).unwrap();
    let (engine, _) = env.start(SCRIPT).await;
    let created = engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0003),
            origin(),
            create(root.to_str().unwrap()),
        )
        .await
        .unwrap();
    assert!(matches!(created, Outcome::Accepted { .. }), "{created:?}");
    create_thread(&engine).await;
    send(&engine, 0, "hi").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;

    // The session idles open; its process works in the project folder.
    let pid = *env.logged_pids().first().expect("the fake logged its pid");
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap();
    assert_eq!(cwd, root.canonicalize().unwrap());
    engine.shutdown().await;
}

/// A version 5 UUID, the kind the engine derives its own ids as.
fn uuid_v5() -> uuid::Uuid {
    uuid::Uuid::from_u128(0x0000_0000_0000_5000_8000_0000_0000_0001)
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_of_the_asks_project_runs_untrusted_in_a_folder_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let asks = env.asks();
    std::fs::create_dir_all(&asks).unwrap();
    let (engine, _) = env.start(SCRIPT).await;
    let created = engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0004),
            origin(),
            create(asks.to_str().unwrap()),
        )
        .await
        .unwrap();
    assert!(matches!(created, Outcome::Accepted { .. }), "{created:?}");
    // Trusting the asks project trusts no ask: each ask's folder is new.
    engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0007),
            origin(),
            ProjectCommand::Trust,
        )
        .await
        .unwrap();
    create_thread(&engine).await;
    send(&engine, 0, "hi").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;

    let pid = *env.logged_pids().first().expect("the fake logged its pid");
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap();
    let own = asks.join(THREAD.to_string());
    assert_eq!(cwd, own.canonicalize().unwrap());
    assert_eq!(opened(&env, 1).await, ["untrusted"]);
    engine.shutdown().await;
}

/// Waits until the fake logged the open of `n` sessions, and returns what
/// each said of the project's trust.
async fn opened(env: &Env, n: usize) -> Vec<String> {
    let until = std::time::Instant::now() + support::PATIENCE;
    loop {
        let opens: Vec<String> = env
            .log_lines()
            .into_iter()
            .filter_map(|l| l.strip_prefix("sent open_session ").map(str::to_owned))
            .collect();
        if opens.len() >= n {
            return opens;
        }
        assert!(std::time::Instant::now() < until, "{:?}", env.log_lines());
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_project_the_user_trusted_opens_trusted_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let root = dir.path().join("demo");
    std::fs::create_dir(&root).unwrap();
    let (engine, _) = env.start(SCRIPT).await;
    let created = engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0005),
            origin(),
            create(root.to_str().unwrap()),
        )
        .await
        .unwrap();
    assert!(matches!(created, Outcome::Accepted { .. }), "{created:?}");

    // A new project is untrusted.
    create_thread(&engine).await;
    send(&engine, 0, "hi").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    assert_eq!(opened(&env, 1).await, ["untrusted"]);

    // Once the user trusts it, the next session opens trusted.
    let trusted = engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0006),
            origin(),
            ProjectCommand::Trust,
        )
        .await
        .unwrap();
    assert!(matches!(trusted, Outcome::Accepted { .. }), "{trusted:?}");
    let other = botd_domain::ThreadId::from_u128(0x8);
    support::create_other(&engine, other, support::command(1)).await;
    support::send_on(&engine, other, support::command(200), 0, "hi").await;
    assert_eq!(opened(&env, 2).await, ["untrusted", "trusted"]);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_with_no_project_opens_an_untrusted_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    create_thread(&engine).await;
    send(&engine, 0, "hi").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    assert_eq!(opened(&env, 1).await, ["untrusted"]);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_stops_loading_project_config_on_its_next_turn_once_untrusted() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let root = dir.path().join("demo");
    std::fs::create_dir(&root).unwrap();
    let (engine, _) = env
        .start("started\nsay hello\ncomplete\n---\nstarted\nsay again\ncomplete\n")
        .await;
    for (id, command) in [
        (0x7, create(root.to_str().unwrap())),
        (0x8, ProjectCommand::Trust),
    ] {
        let outcome = engine
            .dispatch_project(
                PROJECT,
                CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0000 + id),
                origin(),
                command,
            )
            .await
            .unwrap();
        assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    }
    create_thread(&engine).await;
    send(&engine, 0, "hi").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    assert_eq!(opened(&env, 1).await, ["trusted"]);

    // The same thread's next turn does not reuse the trusted session.
    let untrusted = engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0009),
            origin(),
            ProjectCommand::Untrust,
        )
        .await
        .unwrap();
    assert!(
        matches!(untrusted, Outcome::Accepted { .. }),
        "{untrusted:?}"
    );
    send(&engine, 1, "again").await;
    wait_phase(&engine, turn(1), TurnPhase::Completed).await;
    assert_eq!(opened(&env, 2).await, ["trusted", "untrusted"]);
    engine.shutdown().await;
}
