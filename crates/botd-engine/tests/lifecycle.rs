//! The engine around the turns: what it accepts, what it does once it is
//! stopping, and how a thread comes back after its actor stopped.

mod support;

use std::time::Duration;

use botd_domain::{
    Capability, CommandId, PermissionMode, ProviderInstanceId, Rejection, StreamId, ThreadCommand,
    ThreadId, TurnOutcome, TurnPhase,
};
use botd_engine::{Engine, EngineError};
use botd_provider::fake::{FakeDriver, FakeProgram};
use botd_store::testing::Session;
use botd_store::{Outcome, WRITE_LOCK_TABLE};
use support::{
    Env, PATIENCE, Setup, THREAD, command, create_other, create_thread, create_thread_on, outcome,
    send, send_on, settled, still_alive, turn, wait_logged, wait_phase, wait_until, wait_until_on,
};

const OTHER: ThreadId = ThreadId::from_u128(0x8);

#[test]
fn fake_provider() {
    support::fake_provider();
}

#[tokio::test(flavor = "multi_thread")]
async fn commands_after_shutdown_are_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nsay hi\n").await;
    create_thread(&engine).await;
    engine.shutdown().await;

    let sent = engine
        .dispatch(
            THREAD,
            command(100),
            ThreadCommand::Rename {
                title: "later".to_owned(),
            },
        )
        .await;
    assert!(matches!(sent, Err(EngineError::Unavailable)), "{sent:?}");
    let other = engine
        .dispatch(
            ThreadId::from_u128(0x8),
            command(101),
            ThreadCommand::Rename {
                title: "later".to_owned(),
            },
        )
        .await;
    assert!(matches!(other, Err(EngineError::Unavailable)), "{other:?}");
    let types = engine
        .read(|r| {
            r.stream_events(
                botd_domain::StreamId::Thread(THREAD),
                botd_domain::StreamVersion(0),
                100,
            )
        })
        .await
        .unwrap()
        .len();
    assert_eq!(types, 1, "only the thread's creation is stored");
    assert!(env.log_lines().is_empty(), "a provider started");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_the_provider_instance_does_not_allow_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let mut capabilities = FakeDriver::capabilities();
    capabilities
        .permission_modes
        .remove(&PermissionMode::AutoAcceptEdits);
    let (engine, _) = env
        .start_setup(Setup {
            capabilities: Some(capabilities),
            ..Setup::new("started\nhang\n")
        })
        .await;

    let missing = create_thread_on(&engine, 1, "not-configured").await;
    assert_eq!(
        missing,
        Outcome::Rejected(Rejection::ProviderNotConfigured {
            provider: ProviderInstanceId("not-configured".to_owned()),
        })
    );
    create_thread(&engine).await;
    let fake = ProviderInstanceId(support::PROVIDER.to_owned());

    let mode = ThreadCommand::SetPermissionMode {
        mode: PermissionMode::AutoAcceptEdits,
    };
    let refused = engine
        .dispatch(THREAD, command(200), mode.clone())
        .await
        .unwrap();
    assert_eq!(
        refused,
        Outcome::Rejected(Rejection::ProviderLacks {
            provider: fake.clone(),
            capability: Capability::PermissionMode {
                mode: PermissionMode::AutoAcceptEdits,
            },
        })
    );
    // Kept in the receipt: the same id answers the same.
    assert_eq!(
        engine.dispatch(THREAD, command(200), mode).await.unwrap(),
        refused
    );

    engine.shutdown().await;
}

/// A thread whose actor stopped on a store failure comes back as at boot:
/// the turn that lost its session settles, and the thread takes new turns.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_whose_actor_stopped_recovers_as_at_boot() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nhang\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "go").await;
    wait_phase(&engine, turn(0), TurnPhase::Running).await;

    // A second connection makes every write to the log fail at once, as a
    // storage fault would, while reads go on. Every commit fails until the
    // trigger is dropped.
    let fault = env.session();
    fault.execute(
        "CREATE FUNCTION fault() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN RAISE EXCEPTION 'injected'; END $$;
         CREATE TRIGGER fault BEFORE INSERT ON events FOR EACH ROW EXECUTE FUNCTION fault()",
    );
    let failed = tokio::time::timeout(
        Duration::from_secs(120),
        engine.dispatch(
            THREAD,
            CommandId::from_u128(0xF1),
            ThreadCommand::Rename {
                title: "renamed".to_owned(),
            },
        ),
    )
    .await
    .expect("the dispatch never returned");
    assert!(
        matches!(failed, Err(EngineError::Unavailable)),
        "{failed:?}"
    );
    fault.execute("DROP TRIGGER fault ON events");
    drop(fault);

    // The stopped actor closed the session it held.
    let until = std::time::Instant::now() + PATIENCE;
    while env.ledger_entries() != 0 {
        assert!(std::time::Instant::now() < until, "the session stayed open");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let state = wait_phase(&engine, turn(0), TurnPhase::Interrupted).await;
    assert_eq!(
        state.thread().unwrap().turn(turn(0)).unwrap().outcome(),
        Some(&TurnOutcome::Interrupted)
    );

    send(&engine, 1, "again").await;
    wait_phase(&engine, turn(1), TurnPhase::Running).await;
    engine.shutdown().await;
    assert_eq!(env.ledger_entries(), 0);
}

/// Clients mint turn ids per thread, so two threads may hold a turn with
/// the same id. Each runs, and so does a server started after them.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_id_used_on_two_threads_runs_on_both_and_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nsay hi\n").await;
    create_thread(&engine).await;
    create_other(&engine, OTHER, CommandId::from_u128(0xE0)).await;
    send(&engine, 0, "one").await;
    send_on(
        &engine,
        OTHER,
        CommandId::from_u128(0xE1),
        0,
        "same turn id",
    )
    .await;
    for thread in [THREAD, OTHER] {
        wait_until_on(&engine, thread, "the turn to complete", |s| {
            support::phase(s, turn(0)) == Some(TurnPhase::Completed)
        })
        .await;
    }
    engine.shutdown().await;

    // Both turns in flight when the server stops: the next one recovers
    // both, under ids that do not collide either.
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nhang\n").await;
    create_thread(&engine).await;
    create_other(&engine, OTHER, CommandId::from_u128(0xE0)).await;
    send(&engine, 0, "one").await;
    send_on(
        &engine,
        OTHER,
        CommandId::from_u128(0xE1),
        0,
        "same turn id",
    )
    .await;
    for thread in [THREAD, OTHER] {
        wait_until_on(&engine, thread, "the turn to run", |s| {
            support::phase(s, turn(0)) == Some(TurnPhase::Running)
        })
        .await;
    }
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;
    let (engine, boot) = env.start("started\nhang\n").await;
    assert_eq!((boot.recovered, boot.unrecovered.len()), (2, 0), "{boot:?}");
    for thread in [THREAD, OTHER] {
        let state = support::state_of(&engine, thread).await;
        assert_eq!(outcome(&state, turn(0)), Some(TurnOutcome::Interrupted));
    }
    engine.shutdown().await;
}

/// A command id the client already used on another thread is refused to
/// the client. Nothing else changes: the thread's running turn and its
/// provider go on.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_id_used_on_another_thread_is_refused_and_the_turn_runs_on() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nhang\n").await;
    create_thread(&engine).await;
    create_other(&engine, OTHER, CommandId::from_u128(0xF0)).await;
    send(&engine, 0, "go").await;
    wait_phase(&engine, turn(0), TurnPhase::Running).await;
    let pids = env.logged_pids();

    let reused = engine
        .dispatch(
            THREAD,
            CommandId::from_u128(0xF0),
            ThreadCommand::Rename {
                title: "x".to_owned(),
            },
        )
        .await;
    assert!(
        matches!(
            reused,
            Err(EngineError::CommandIdTaken {
                stream: StreamId::Thread(OTHER)
            })
        ),
        "{reused:?}"
    );
    let renamed = engine
        .dispatch(
            THREAD,
            CommandId::from_u128(0xF1),
            ThreadCommand::Rename {
                title: "x".to_owned(),
            },
        )
        .await
        .unwrap();
    assert!(matches!(renamed, Outcome::Accepted { .. }), "{renamed:?}");
    let state = support::state(&engine).await;
    assert_eq!(support::phase(&state, turn(0)), Some(TurnPhase::Running));
    assert!(pids.iter().all(|&p| support::alive(p)), "{pids:?}");
    assert_eq!(support::count_lines(&env, "pid"), 1);

    let asked = engine
        .dispatch(
            THREAD,
            command(300),
            ThreadCommand::Interrupt { turn: turn(0) },
        )
        .await
        .unwrap();
    assert!(matches!(asked, Outcome::Accepted { .. }), "{asked:?}");
    wait_until(&engine, "the turn to settle", |s| settled(s, turn(0))).await;
    engine.shutdown().await;
    assert_eq!(still_alive(&pids), Vec::<i32>::new());
}

/// The fake, started a second late: the first call of its session waits
/// that long for an answer.
fn late_fake() -> FakeProgram {
    let exe = std::env::current_exe().unwrap();
    #[cfg(unix)]
    return FakeProgram {
        program: "/bin/sh".into(),
        args: vec![
            "-c".to_owned(),
            "/bin/sleep 1; exec \"$0\" fake_provider --exact --nocapture --test-threads=1"
                .to_owned(),
            exe.to_string_lossy().into_owned(),
        ],
    };
    // cmd drops the quotes Rust puts around the line, so the test binary's
    // path must hold no spaces. ping waits the second.
    #[cfg(windows)]
    return FakeProgram {
        program: std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\cmd.exe"),
        args: vec![
            "/c".to_owned(),
            format!(
                "ping -n 2 127.0.0.1 >nul & {} fake_provider --exact --nocapture --test-threads=1",
                exe.display()
            ),
        ],
    };
}

/// Starts a turn and leaves the provider's binding of the thread unread
/// in the actor's mailbox: the actor sits in a rename's commit, which
/// `lock` holds up, while the runner waits for the binding to be recorded.
/// Returns the rename.
async fn bind_while_committing(
    env: &Env,
    engine: &Engine,
    lock: &Session,
) -> tokio::task::JoinHandle<Result<Outcome, EngineError>> {
    create_thread(engine).await;
    send(engine, 0, "go").await;
    wait_logged(env, "sent ensure_thread").await;
    lock.execute(&format!(
        "BEGIN; LOCK TABLE {WRITE_LOCK_TABLE} IN EXCLUSIVE MODE"
    ));
    let renaming = tokio::spawn({
        let engine = engine.clone();
        async move {
            engine
                .dispatch(
                    THREAD,
                    command(300),
                    ThreadCommand::Rename {
                        title: "renamed".to_owned(),
                    },
                )
                .await
        }
    });
    wait_logged(env, "ensure_thread").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    renaming
}

/// An actor that stops with a binding unread in its mailbox still stops,
/// and the engine shuts down.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_returns_while_a_binding_waits_unread() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            program: Some(late_fake()),
            ..Setup::new("started\nhang\n")
        })
        .await;
    let lock = env.session();
    let renaming = bind_while_committing(&env, &engine, &lock).await;

    let stopping = tokio::spawn({
        let engine = engine.clone();
        async move { engine.shutdown().await }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    lock.execute("ROLLBACK");
    tokio::time::timeout(Duration::from_secs(15), stopping)
        .await
        .expect("shutdown hung")
        .unwrap();
    let renamed = renaming.await.unwrap().unwrap();
    assert!(matches!(renamed, Outcome::Accepted { .. }), "{renamed:?}");
    assert_eq!(env.ledger_entries(), 0);
    assert_eq!(still_alive(&env.logged_pids()), Vec::<i32>::new());
}

/// An actor that stops on a store failure with a binding unread in its
/// mailbox closes its session and steps aside, and the thread comes back.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_failure_while_a_binding_waits_unread_restarts_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            program: Some(late_fake()),
            ..Setup::new("started\nhang\n")
        })
        .await;
    let lock = env.session();
    let renaming = bind_while_committing(&env, &engine, &lock).await;

    // Every write fails from the held-up rename on.
    lock.execute(
        "CREATE FUNCTION fault() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN RAISE EXCEPTION 'injected'; END $$;
         CREATE TRIGGER fault BEFORE INSERT ON events FOR EACH ROW EXECUTE FUNCTION fault();
         COMMIT",
    );
    let failed = tokio::time::timeout(Duration::from_secs(30), renaming)
        .await
        .expect("the rename was never answered")
        .unwrap();
    assert!(
        matches!(failed, Err(EngineError::Unavailable)),
        "{failed:?}"
    );
    lock.execute("DROP TRIGGER fault ON events");
    drop(lock);

    let until = std::time::Instant::now() + PATIENCE;
    loop {
        let renamed = tokio::time::timeout(
            Duration::from_secs(5),
            engine.dispatch(
                THREAD,
                command(301),
                ThreadCommand::Rename {
                    title: "again".to_owned(),
                },
            ),
        )
        .await
        .expect("the thread stopped answering");
        match renamed {
            Ok(outcome) => {
                assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
                break;
            }
            Err(EngineError::Unavailable) if std::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => panic!("{e:?}"),
        }
    }
    let state = wait_phase(&engine, turn(0), TurnPhase::Interrupted).await;
    assert_eq!(outcome(&state, turn(0)), Some(TurnOutcome::Interrupted));
    assert_eq!(env.ledger_entries(), 0);
    assert_eq!(still_alive(&env.logged_pids()), Vec::<i32>::new());
    engine.shutdown().await;
}

/// The id the engine derives for a thread's effect: a version 5 UUID in a
/// namespace anyone can read in its source.
fn engine_id(purpose: &str, source: uuid::Uuid) -> CommandId {
    const NAMESPACE: uuid::Uuid = uuid::Uuid::from_u128(0x7479_7433_2d65_6e67_696e_6500_0000_0001);
    let mut name = THREAD.as_uuid().as_bytes().to_vec();
    name.extend_from_slice(source.as_bytes());
    name.extend_from_slice(purpose.as_bytes());
    CommandId::from_uuid(uuid::Uuid::new_v5(&NAMESPACE, &name))
}

/// A client that sends an interrupt under the id the engine derives for
/// the interrupt's effect is refused, and nothing else happens: the thread
/// takes the next command, the turn and its provider run on, and doing it
/// again on the next turn does not stop the thread.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_under_an_id_the_engine_derives_is_refused_and_the_turn_runs_on() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nhang\n---\nstarted\nhang\n").await;
    create_thread(&engine).await;
    for n in [0, 1] {
        send(&engine, n, "go").await;
        wait_phase(&engine, turn(n), TurnPhase::Running).await;
        let forged = engine_id("provider.interrupt", turn(n).as_uuid());
        let refused = engine
            .dispatch(THREAD, forged, ThreadCommand::Interrupt { turn: turn(n) })
            .await;
        assert!(refused.is_err(), "{refused:?}");

        let renamed = engine
            .dispatch(
                THREAD,
                command(310 + u128::from(n)),
                ThreadCommand::Rename {
                    title: format!("turn {n}"),
                },
            )
            .await
            .unwrap();
        assert!(matches!(renamed, Outcome::Accepted { .. }), "{renamed:?}");
        let state = support::state(&engine).await;
        assert_eq!(support::phase(&state, turn(n)), Some(TurnPhase::Running));
        let pids = env.logged_pids();
        assert_eq!(pids.len(), 1, "the provider was restarted");
        assert!(support::alive(pids[0]));

        let asked = engine
            .dispatch(
                THREAD,
                command(320 + u128::from(n)),
                ThreadCommand::Interrupt { turn: turn(n) },
            )
            .await
            .unwrap();
        assert!(matches!(asked, Outcome::Accepted { .. }), "{asked:?}");
        let state = wait_until(&engine, "the turn to settle", |s| settled(s, turn(n))).await;
        assert_eq!(outcome(&state, turn(n)), Some(TurnOutcome::Interrupted));
    }
    engine.shutdown().await;
}
