//! Project commands, and threads whose sessions run in their project.

mod support;

use botd_domain::{
    CommandId, Event, ProjectCommand, ProjectEvent, ProjectStream, Rejection, TurnPhase,
};
use botd_engine::{EngineError, Outcome};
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
        .dispatch_project(PROJECT, id, create("/srv/demo"))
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
        .dispatch_project(PROJECT, id, ProjectCommand::Remove)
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
        .dispatch_project(PROJECT, derived, create("/srv/demo"))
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
async fn a_thread_of_the_asks_project_runs_in_a_folder_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let asks = env.asks();
    std::fs::create_dir_all(&asks).unwrap();
    let (engine, _) = env.start(SCRIPT).await;
    let created = engine
        .dispatch_project(
            PROJECT,
            CommandId::from_u128(0x7000_0000_0000_7000_8000_0000_0000_0004),
            create(asks.to_str().unwrap()),
        )
        .await
        .unwrap();
    assert!(matches!(created, Outcome::Accepted { .. }), "{created:?}");
    create_thread(&engine).await;
    send(&engine, 0, "hi").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;

    let pid = *env.logged_pids().first().expect("the fake logged its pid");
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap();
    let own = asks.join(THREAD.to_string());
    assert_eq!(cwd, own.canonicalize().unwrap());
    engine.shutdown().await;
}
