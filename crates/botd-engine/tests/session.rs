//! What the engine does with a live provider session: interrupts, a
//! provider that ignores them or dies, calls that never return, answers
//! the provider refuses, streaming, subscribers and idle sessions.

mod support;

use botd_store::testing::origin;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use botd_domain::{
    CommandId, DeltaChannel, Event, Feature, ThreadCommand, ThreadId, TurnCheckpoint, TurnId,
    TurnOutcome, TurnPhase,
};
use botd_engine::{Checkpointer, Engine};
use botd_provider::fake::{FakeDriver, FakeProgram};
use botd_provider::{BoxFuture, ProcessLedger};
use botd_store::Outcome;
use support::{
    Env, PATIENCE, Setup, Stuck, THREAD, answer, assert_nothing_open, create_thread, send, settled,
    still_alive, stored_types, turn, wait_logged, wait_no_pending_effects, wait_phase, wait_until,
};

#[test]
fn fake_provider() {
    support::fake_provider();
}

async fn interrupt(engine: &Engine, n: u128, turn: TurnId) -> Outcome {
    engine
        .dispatch(
            THREAD,
            CommandId::from_u128(0x1_0000 + n),
            origin(),
            ThreadCommand::Interrupt { turn },
        )
        .await
        .unwrap()
}

fn outcome(state: &botd_domain::ThreadStream, t: TurnId) -> Option<TurnOutcome> {
    state.thread()?.turn(t)?.outcome().cloned()
}

fn count(env: &Env, prefix: &str) -> usize {
    env.log_lines()
        .iter()
        .filter(|l| l.starts_with(prefix))
        .count()
}

/// Waits until the ledger holds `n` entries.
async fn wait_entries(env: &Env, n: usize) {
    let until = Instant::now() + PATIENCE;
    while env.ledger_entries() != n {
        assert!(
            Instant::now() < until,
            "the ledger still holds {} entries, not {n}",
            env.ledger_entries()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until the engine has sent the silent provider its first call,
/// which never returns.
async fn wait_silent_running(env: &Env) {
    wait_logged(env, "sent ensure_thread").await;
}

/// A provider that never answers: a process that reads nothing and says
/// nothing until it is killed.
fn silent() -> FakeProgram {
    FakeProgram {
        program: "/bin/sleep".into(),
        args: vec!["600".to_owned()],
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_stops_the_turn_and_the_session_takes_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    // Long enough that only a fake that never answers can miss it: a missed
    // interrupt closes the session, and the next turn gets a new process.
    let (engine, _) = env
        .start_setup(Setup {
            interrupt_timeout: Duration::from_secs(60),
            ..Setup::new("started\nhang\n---\nstarted\nsay again\n")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "go").await;
    wait_phase(&engine, turn(0), TurnPhase::Running).await;

    let asked = interrupt(&engine, 0, turn(0)).await;
    assert!(matches!(asked, Outcome::Accepted { .. }), "{asked:?}");
    let state = wait_phase(&engine, turn(0), TurnPhase::Interrupted).await;
    assert_eq!(outcome(&state, turn(0)), Some(TurnOutcome::Interrupted));
    assert_eq!(count(&env, "interrupt"), 1);

    send(&engine, 1, "again").await;
    let state = wait_phase(&engine, turn(1), TurnPhase::Completed).await;
    assert_nothing_open(&state);
    // The same process took both turns.
    assert_eq!(count(&env, "pid"), 1);
    engine.shutdown().await;
    assert_eq!(env.ledger_entries(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_the_provider_ignores_closes_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            interrupt_timeout: Duration::from_millis(300),
            ..Setup::new("ignore-interrupts\nstarted\nhang\n")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "go").await;
    wait_phase(&engine, turn(0), TurnPhase::Running).await;
    interrupt(&engine, 0, turn(0)).await;

    let state = wait_phase(&engine, turn(0), TurnPhase::Interrupted).await;
    assert_nothing_open(&state);
    wait_entries(&env, 0).await;
    assert_eq!(still_alive(&env.logged_pids()), Vec::<i32>::new());
    engine.shutdown().await;
}

/// A provider that declares no interrupt is never asked to stop: the
/// engine closes its session, which ends the turn.
#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_of_a_provider_that_has_none_closes_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let mut capabilities = FakeDriver::capabilities();
    capabilities.features.remove(&Feature::Interrupt);
    let (engine, _) = env
        .start_setup(Setup {
            capabilities: Some(capabilities),
            ..Setup::new("started\nhang\n")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "go").await;
    wait_phase(&engine, turn(0), TurnPhase::Running).await;
    assert!(matches!(
        interrupt(&engine, 0, turn(0)).await,
        Outcome::Accepted { .. }
    ));

    let state = wait_phase(&engine, turn(0), TurnPhase::Interrupted).await;
    assert_nothing_open(&state);
    wait_entries(&env, 0).await;
    assert_eq!(still_alive(&env.logged_pids()), Vec::<i32>::new());
    assert!(env.log_lines().iter().all(|l| l != "interrupt"));

    // The thread is not stuck: the next turn gets a new process.
    send(&engine, 1, "again").await;
    wait_phase(&engine, turn(1), TurnPhase::Running).await;
    assert_eq!(count(&env, "pid"), 2);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_that_dies_mid_turn_fails_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\ncommand make\ndie 3\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "build").await;

    let state = wait_phase(&engine, turn(0), TurnPhase::Failed).await;
    assert!(
        matches!(outcome(&state, turn(0)), Some(TurnOutcome::Failed { .. })),
        "{state:#?}"
    );
    wait_no_pending_effects(&engine).await;
    assert_nothing_open(&support::state(&engine).await);
    wait_entries(&env, 0).await;

    // The thread is not stuck: the next turn gets a new process.
    send(&engine, 1, "again").await;
    wait_phase(&engine, turn(1), TurnPhase::Failed).await;
    assert_eq!(count(&env, "pid"), 2);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_the_provider_dropped_is_recorded_as_not_delivered() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("drop\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "never read").await;

    let state = wait_phase(&engine, turn(0), TurnPhase::Interrupted).await;
    let t = state.thread().unwrap().turn(turn(0)).unwrap();
    assert!(t.prompt_dropped(), "{t:?}");
    assert!(!t.prompt_delivered(), "{t:?}");
    assert!(
        stored_types(&engine)
            .await
            .contains(&"prompt_dropped".to_owned())
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn streamed_text_reaches_subscribers_as_deltas() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nstream one two three\n").await;
    let mut deltas = engine.subscribe_deltas();
    create_thread(&engine).await;
    send(&engine, 0, "count").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;

    let mut text = String::new();
    while let Ok(delta) = deltas.try_recv() {
        assert_eq!((delta.thread, delta.turn), (THREAD, turn(0)));
        assert_eq!(delta.channel, DeltaChannel::AssistantText);
        text.push_str(&delta.text);
    }
    assert_eq!(text, "one two three");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscriber_sees_every_committed_event_once_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nsay hi\n").await;
    let mut committed = engine.subscribe();
    create_thread(&engine).await;
    send(&engine, 0, "hello").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;

    let mut seen = Vec::new();
    while let Ok(batch) = committed.try_recv() {
        seen.extend(batch.iter().cloned());
    }
    let sequences: Vec<_> = seen.iter().map(|e| e.sequence.0).collect();
    assert!(sequences.windows(2).all(|w| w[0] < w[1]), "{sequences:?}");
    let types: Vec<_> = seen
        .iter()
        .map(|e| {
            assert!(matches!(e.event, Event::Thread { thread, .. } if thread == THREAD));
            e.event.encode().unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(types, stored_types(&engine).await);
    engine.shutdown().await;
}

/// A provider that takes a session and never answers holds nothing up
/// past the call deadline: the turn fails and the process is killed.
#[tokio::test(flavor = "multi_thread")]
async fn a_provider_that_never_answers_is_abandoned_at_the_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            program: Some(silent()),
            call_timeout: Duration::from_millis(500),
            ..Setup::new("")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "anyone there").await;

    let state = wait_phase(&engine, turn(0), TurnPhase::Failed).await;
    let Some(TurnOutcome::Failed { message }) = outcome(&state, turn(0)) else {
        panic!("{state:#?}");
    };
    assert!(message.contains("did not answer"), "{message}");
    wait_entries(&env, 0).await;
    engine.shutdown().await;
}

/// An interrupt does not wait for a call in flight to reach its deadline.
#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_cuts_through_a_call_that_never_returns() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            program: Some(silent()),
            call_timeout: Duration::from_secs(600),
            ..Setup::new("")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "anyone there").await;
    wait_silent_running(&env).await;

    let asked = Instant::now();
    interrupt(&engine, 0, turn(0)).await;
    wait_phase(&engine, turn(0), TurnPhase::Interrupted).await;
    assert!(
        asked.elapsed() < Duration::from_secs(10),
        "{:?}",
        asked.elapsed()
    );
    wait_entries(&env, 0).await;
    engine.shutdown().await;
}

/// Shutdown does not wait for a call in flight or a checkpoint capture.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_cuts_through_a_call_that_never_returns_and_a_stuck_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            program: Some(silent()),
            call_timeout: Duration::from_secs(600),
            ..Setup::new("")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "anyone there").await;
    wait_silent_running(&env).await;
    tokio::time::timeout(Duration::from_secs(10), engine.shutdown())
        .await
        .expect("shutdown waited on the provider");
    // A start cut short while its entry was being written is killed as
    // soon as the write returns, which may be just after shutdown.
    wait_entries(&env, 0).await;

    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            checkpoints: Arc::new(Stuck),
            call_timeout: Duration::from_secs(600),
            ..Setup::new("started\nsay hi\n")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "hello").await;
    wait_phase(&engine, turn(0), TurnPhase::Finishing).await;
    tokio::time::timeout(Duration::from_secs(10), engine.shutdown())
        .await
        .expect("shutdown waited on the checkpoint");
    assert_eq!(env.ledger_entries(), 0);
}

/// An answer the provider does not take ends the turn, rather than leave
/// it waiting on a request the domain shows answered.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_the_provider_refuses_ends_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start("started\nreject-answers\nask delete it\nhang\n")
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "clean").await;
    let state = wait_phase(&engine, turn(0), TurnPhase::WaitingOnUser).await;
    answer(&engine, 0, state.thread().unwrap().requests()[0].id()).await;

    let state = wait_until(&engine, "the turn to end", |s| {
        s.thread()
            .and_then(|t| t.turn(turn(0)))
            .is_some_and(|t| t.phase().is_settled())
    })
    .await;
    let Some(TurnOutcome::Failed { message }) = outcome(&state, turn(0)) else {
        panic!("{state:#?}");
    };
    assert!(message.contains("did not take the answer"), "{message}");
    wait_no_pending_effects(&engine).await;
    assert_nothing_open(&support::state(&engine).await);
    wait_entries(&env, 0).await;
    engine.shutdown().await;
}

/// A session with nothing to do is closed, and the next turn opens a new
/// one that resumes the native thread.
#[tokio::test(flavor = "multi_thread")]
async fn an_idle_session_is_closed_and_the_next_turn_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            session_idle_timeout: Duration::from_millis(300),
            bots: botd_engine::BotsConfig::default(),
            ..Setup::new("started\nsay hi\n")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "one").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_entries(&env, 0).await;
    assert_eq!(count(&env, "eof"), 1);

    send(&engine, 1, "two").await;
    wait_phase(&engine, turn(1), TurnPhase::Completed).await;
    let ensures: Vec<_> = env
        .log_lines()
        .into_iter()
        .filter(|l| l.starts_with("ensure_thread"))
        .collect();
    assert_eq!(ensures.len(), 2, "{ensures:?}");
    assert_eq!(ensures[0], "ensure_thread -");
    assert!(ensures[1].starts_with("ensure_thread fake-"), "{ensures:?}");
    engine.shutdown().await;
}

/// The provider dies at the end of each turn, with more queued. Each turn
/// runs on a process of its own and fails for its own reason: the end of
/// one turn's session, which reaches the engine after the turn ended,
/// never ends the next.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_ends_after_its_turn_does_not_end_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nsay a\ndie 3\n").await;
    create_thread(&engine).await;
    let texts = ["one", "two", "three"];
    for (n, text) in (0..).zip(texts) {
        send(&engine, n, text).await;
    }

    let state = wait_until(&engine, "every turn to settle", |s| {
        (0..3).all(|n| settled(s, turn(n)))
    })
    .await;
    for n in 0..3 {
        assert_eq!(
            outcome(&state, turn(n)),
            Some(TurnOutcome::Failed {
                message: "the provider process exited".to_owned()
            }),
            "turn {n}: {state:#?}"
        );
    }
    let starts: Vec<_> = env
        .log_lines()
        .into_iter()
        .filter(|l| l.starts_with("start_turn"))
        .collect();
    assert_eq!(starts, texts.map(|t| format!("start_turn {t}")));
    assert_eq!(count(&env, "pid"), 3);
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
    assert_eq!(env.ledger_entries(), 0);
}

/// A session that ends without its adapter reporting the turn ended still
/// ends that turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_ends_without_reporting_its_turn_ends_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nvanish\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "go").await;

    let state = wait_phase(&engine, turn(0), TurnPhase::Failed).await;
    assert_eq!(
        outcome(&state, turn(0)),
        Some(TurnOutcome::Failed {
            message: "the provider session ended".to_owned()
        })
    );
    wait_no_pending_effects(&engine).await;
    wait_entries(&env, 0).await;
    engine.shutdown().await;
}

/// An event the session reports for another thread changes nothing on
/// this one.
#[tokio::test(flavor = "multi_thread")]
async fn an_event_for_another_thread_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nstray not mine\nsay mine\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "go").await;

    let state = wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    let texts: Vec<_> = state
        .thread()
        .unwrap()
        .items()
        .iter()
        .map(|i| i.content().clone())
        .collect();
    assert_eq!(
        texts,
        [
            botd_domain::ItemContent::UserMessage(botd_domain::UserMessage {
                text: "go".to_owned(),
                attachments: vec![],
            }),
            botd_domain::ItemContent::Provider(botd_domain::ProviderContent::AssistantMessage {
                text: "mine".to_owned(),
            }),
        ]
    );
    engine.shutdown().await;
}

/// Records, at each turn-end capture, the provider processes still alive.
struct Liveness {
    ledger: PathBuf,
    alive: Arc<Mutex<Vec<Vec<i32>>>>,
}

impl Checkpointer for Liveness {
    fn turn_end(&self, _thread: ThreadId, _turn: TurnId) -> BoxFuture<'_, TurnCheckpoint> {
        let alive = ProcessLedger::read_entries(&self.ledger)
            .unwrap_or_default()
            .into_iter()
            .map(|entry| entry.pid)
            .filter(|&pid| support::alive(pid))
            .collect();
        self.alive.lock().unwrap().push(alive);
        Box::pin(async { TurnCheckpoint::NotCaptured })
    }
}

/// Starts turn 0 with every turn-end capture watching for a live
/// provider, and runs `act`. Returns the failure turn 0 settles with and
/// what each capture saw.
async fn ended_by_the_engine(
    setup: Setup,
    act: impl AsyncFnOnce(&Engine),
) -> (String, Vec<Vec<i32>>) {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let alive = Arc::new(Mutex::new(Vec::new()));
    let (engine, _) = env
        .start_setup(Setup {
            checkpoints: Arc::new(Liveness {
                ledger: env.ledger_dir(),
                alive: Arc::clone(&alive),
            }),
            ..setup
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "go").await;
    act(&engine).await;
    let state = wait_until(&engine, "the turn to settle", |s| settled(s, turn(0))).await;
    let Some(TurnOutcome::Failed { message }) = outcome(&state, turn(0)) else {
        panic!("{state:#?}");
    };
    engine.shutdown().await;
    let seen = alive.lock().unwrap().clone();
    (message, seen)
}

/// A turn whose start missed its deadline settles only once its provider
/// is gone, here one that lingers on close, and fails for the deadline,
/// not for the provider's exit.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_whose_start_failed_settles_once_its_provider_is_gone() {
    let (message, seen) = ended_by_the_engine(
        Setup {
            program: Some(silent()),
            call_timeout: Duration::from_millis(500),
            ..Setup::new("")
        },
        async |_| {},
    )
    .await;
    assert!(message.contains("did not answer"), "{message}");
    assert_eq!(
        seen,
        [Vec::<i32>::new()],
        "a capture ran beside the provider"
    );
}

/// A turn whose answer the provider refused settles only once its
/// provider is gone, here one that ignores its stdin closing, and fails
/// for the refusal, not for the provider's exit.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_whose_answer_was_refused_settles_once_its_provider_is_gone() {
    let (message, seen) = ended_by_the_engine(
        Setup::new("ignore-eof\nreject-answers\nstarted\nask Run it?\n"),
        async |engine| {
            let state = wait_phase(engine, turn(0), TurnPhase::WaitingOnUser).await;
            answer(engine, 0, state.thread().unwrap().requests()[0].id()).await;
        },
    )
    .await;
    assert!(message.contains("did not take the answer"), "{message}");
    assert_eq!(
        seen,
        [Vec::<i32>::new()],
        "a capture ran beside the provider"
    );
}

/// An interrupt of a turn whose start still waits behind the close of an
/// idle session ends the turn before it reaches the provider, and the
/// thread takes the next turn.
#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_before_a_queued_start_keeps_the_turn_from_the_provider() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    // The fake ignores its stdin closing, so an idle close waits out its
    // grace before the process is killed.
    let (engine, _) = env
        .start_setup(Setup {
            session_idle_timeout: Duration::from_millis(200),
            bots: botd_engine::BotsConfig::default(),
            ..Setup::new("ignore-eof\nstarted\nsay done\n")
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "one").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_logged(&env, "eof").await;

    send(&engine, 1, "two").await;
    let asked = interrupt(&engine, 1, turn(1)).await;
    assert!(matches!(asked, Outcome::Accepted { .. }), "{asked:?}");
    let state = wait_until(&engine, "the turn to settle", |s| settled(s, turn(1))).await;
    assert_eq!(outcome(&state, turn(1)), Some(TurnOutcome::Interrupted));
    assert_eq!(count(&env, "start_turn"), 1, "{:?}", env.log_lines());

    send(&engine, 2, "three").await;
    wait_phase(&engine, turn(2), TurnPhase::Completed).await;
    assert_eq!(count(&env, "start_turn"), 2);
    engine.shutdown().await;
}

/// A turn the provider ends saying its native thread is broken closes the
/// session, though the process would run on, and the next turn gets a new
/// process.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_leaves_its_thread_broken_closes_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nbroken\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "one").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    let first = env.logged_pids();
    assert_eq!(first.len(), 1);
    wait_entries(&env, 0).await;
    assert_eq!(still_alive(&first), Vec::<i32>::new());

    send(&engine, 1, "two").await;
    wait_phase(&engine, turn(1), TurnPhase::Completed).await;
    assert_eq!(count(&env, "pid"), 2);
    engine.shutdown().await;
}
