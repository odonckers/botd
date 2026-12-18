//! A provider request waits for the user. Nothing answers it but a client
//! command: not a timer and not the engine. `crash.rs` covers a restart.

mod support;

use botd_store::testing::origin;
use std::time::Duration;

use botd_domain::{CommandId, RequestAnswer, ThreadCommand, TurnOutcome, TurnPhase};
use botd_store::Outcome;
use support::{Env, THREAD, answer, answers, create_thread, phase, send, turn, wait_phase};

#[test]
fn fake_provider() {
    support::fake_provider();
}

const SCRIPT: &str = "
started
ask run rm -rf build
say done
complete
";

/// How long an unanswered approval is watched: past the interrupt timeout
/// and many times past any delay the engine or fake has.
const WAIT: Duration = Duration::from_secs(5);

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_waits_until_a_client_answers_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    create_thread(&engine).await;
    send(&engine, 0, "clean up").await;
    let state = wait_phase(&engine, turn(0), TurnPhase::WaitingOnUser).await;
    let request = state.thread().unwrap().requests()[0].id();

    tokio::time::sleep(WAIT).await;
    let state = support::state(&engine).await;
    assert_eq!(phase(&state, turn(0)), Some(TurnPhase::WaitingOnUser));
    assert_eq!(
        state
            .thread()
            .unwrap()
            .request(request)
            .unwrap()
            .resolution(),
        None
    );
    assert_eq!(answers(&env), Vec::<String>::new());

    let outcome = engine
        .dispatch(
            THREAD,
            CommandId::from_u128(0xA1),
            origin(),
            ThreadCommand::AnswerRequest {
                request,
                answer: RequestAnswer::Choose {
                    option: "allow".to_owned(),
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    let state = wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    assert_eq!(
        state.thread().unwrap().turn(turn(0)).unwrap().outcome(),
        Some(&TurnOutcome::Completed)
    );
    assert_eq!(answers(&env), ["answer r1 allow"]);
    engine.shutdown().await;
}

/// Providers number requests per process. A thread's second process asks
/// its first approval under the same native id as the first process did,
/// and it is a new request the user sees and answers.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_session_reusing_a_native_request_id_asks_again() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    // Each turn runs in a new process: the fake exits after the answer.
    let (engine, _) = env.start("started\nask approve\ndie 1\n").await;
    create_thread(&engine).await;

    send(&engine, 0, "one").await;
    let state = wait_phase(&engine, turn(0), TurnPhase::WaitingOnUser).await;
    let first = state.thread().unwrap().requests()[0].id();
    answer(&engine, 0, first).await;
    wait_phase(&engine, turn(0), TurnPhase::Failed).await;

    send(&engine, 1, "two").await;
    let state = wait_phase(&engine, turn(1), TurnPhase::WaitingOnUser).await;
    let thread = state.thread().unwrap();
    let second = thread.requests().last().unwrap();
    assert_ne!(second.id(), first);
    assert_eq!(second.turn(), turn(1));
    answer(&engine, 1, second.id()).await;
    wait_phase(&engine, turn(1), TurnPhase::Failed).await;
    assert_eq!(answers(&env), ["answer r1 allow", "answer r1 allow"]);
    engine.shutdown().await;
}
