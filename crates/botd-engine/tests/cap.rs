//! A profile runs at most its cap of sessions: a turn past the
//! cap closes the profile's longest-idle session, or waits until one
//! closes.

mod support;

use std::num::NonZeroUsize;
use std::time::Duration;

use botd_domain::{ProfileId, ThreadId, TurnPhase};
use botd_engine::{Engine, SessionCount};
use support::{
    Env, HARNESS, Setup, answer, command, count_lines, create_other, create_thread, phase, send,
    send_on, turn, wait_phase, wait_until_on,
};

const OTHER: ThreadId = ThreadId::from_u128(0x8);

#[test]
fn fake_harness() {
    support::fake_harness();
}

fn capped_at_one(script: &str) -> Setup {
    Setup {
        max_sessions: NonZeroUsize::new(1),
        ..Setup::new(script)
    }
}

fn running(engine: &Engine) -> usize {
    let SessionCount { running, max } = engine.sessions(&ProfileId(HARNESS.to_owned()));
    assert_eq!(max, NonZeroUsize::new(1));
    running
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_past_the_cap_closes_the_idle_session_of_another_thread() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start_setup(capped_at_one("started\nsay hi\n")).await;
    create_thread(&engine).await;
    create_other(&engine, OTHER, command(1)).await;

    send(&engine, 0, "one").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    assert_eq!(running(&engine), 1);
    assert_eq!(count_lines(&env, "eof"), 0, "the idle session still runs");

    send_on(&engine, OTHER, command(201), 0, "two").await;
    wait_until_on(&engine, OTHER, "the other thread's turn", |s| {
        phase(s, turn(0)) == Some(TurnPhase::Completed)
    })
    .await;
    assert_eq!(count_lines(&env, "pid"), 2);
    assert_eq!(count_lines(&env, "eof"), 1, "the first session was closed");
    assert_eq!(running(&engine), 1);
    assert_eq!(env.ledger_entries(), 1);
    engine.shutdown().await;
    assert_eq!(running(&engine), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_past_the_cap_waits_while_every_session_is_busy() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(capped_at_one("started\nask go on?\nsay done\n"))
        .await;
    create_thread(&engine).await;
    create_other(&engine, OTHER, command(1)).await;

    send(&engine, 0, "one").await;
    let state = wait_phase(&engine, turn(0), TurnPhase::WaitingOnUser).await;
    send_on(&engine, OTHER, command(201), 0, "two").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let other = support::state_of(&engine, OTHER).await;
    assert_eq!(phase(&other, turn(0)), Some(TurnPhase::Starting));
    assert_eq!(count_lines(&env, "pid"), 1, "no second session opened");
    assert_eq!(running(&engine), 1, "the interrupted wait took no slot");
    assert_eq!(running(&engine), 1);

    answer(&engine, 0, state.thread().unwrap().requests()[0].id()).await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_until_on(&engine, OTHER, "the other thread's turn to start", |s| {
        phase(s, turn(0)) == Some(TurnPhase::WaitingOnUser)
    })
    .await;
    assert_eq!(count_lines(&env, "pid"), 2);
    assert_eq!(count_lines(&env, "eof"), 1, "the first session was closed");
    assert_eq!(running(&engine), 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_waiting_for_a_session_can_be_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start_setup(capped_at_one("started\nhang\n")).await;
    create_thread(&engine).await;
    create_other(&engine, OTHER, command(1)).await;

    send(&engine, 0, "one").await;
    wait_phase(&engine, turn(0), TurnPhase::Running).await;
    send_on(&engine, OTHER, command(201), 0, "two").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let outcome = engine
        .dispatch(
            OTHER,
            command(301),
            botd_store::testing::origin(),
            botd_domain::ThreadCommand::Interrupt { turn: turn(0) },
        )
        .await
        .unwrap();
    assert!(
        matches!(outcome, botd_store::Outcome::Accepted { .. }),
        "{outcome:?}"
    );
    wait_until_on(&engine, OTHER, "the waiting turn to end", |s| {
        phase(s, turn(0)) == Some(TurnPhase::Interrupted)
    })
    .await;
    assert_eq!(count_lines(&env, "pid"), 1, "no second session opened");
    assert_eq!(
        phase(&support::state(&engine).await, turn(0)),
        Some(TurnPhase::Running)
    );
    engine.shutdown().await;
}
