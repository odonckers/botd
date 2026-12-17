//! A turn from a sent message to settled, through a real store and the
//! fake provider as a real process.

mod support;

use botd_domain::{
    ItemContent, ProviderContent, TurnCheckpoint, TurnOutcome, TurnPhase, Usage, UserMessage,
};
use botd_store::Outcome;
use support::{
    Env, assert_nothing_open, create_thread, send, still_alive, stored_types, turn,
    wait_no_pending_effects, wait_phase,
};

#[test]
fn fake_provider() {
    support::fake_provider();
}

const SCRIPT: &str = "
started
say Looking at the folder.
command ls
done a.txt
usage 100 20
complete
";

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_runs_from_message_to_settled() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    create_thread(&engine).await;
    let sent = send(&engine, 0, "list the files").await;
    assert!(matches!(sent, Outcome::Accepted { .. }), "{sent:?}");

    let state = wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;

    assert_eq!(
        stored_types(&engine).await,
        [
            "thread_created",
            "turn_queued",
            "turn_starting",
            "native_thread_bound",
            "turn_running",
            "item_recorded",
            "item_recorded",
            "item_closed",
            "usage_recorded",
            "turn_finishing",
            "turn_settled",
        ]
    );
    let thread = state.thread().unwrap();
    let settled = thread.turn(turn(0)).unwrap();
    assert_eq!(settled.outcome(), Some(&TurnOutcome::Completed));
    assert_eq!(settled.checkpoint(), Some(&TurnCheckpoint::NotCaptured));
    assert!(settled.prompt_delivered());
    assert_eq!(
        settled.usage(),
        Some(Usage {
            input_tokens: 100,
            output_tokens: 20,
            ..Usage::default()
        })
    );
    let contents: Vec<_> = thread.items().iter().map(|i| i.content().clone()).collect();
    assert_eq!(
        contents,
        [
            ItemContent::UserMessage(UserMessage {
                text: "list the files".to_owned(),
                attachments: vec![],
            }),
            ItemContent::Provider(ProviderContent::AssistantMessage {
                text: "Looking at the folder.".to_owned(),
            }),
            ItemContent::Provider(ProviderContent::Command {
                command: "ls".to_owned(),
            }),
        ]
    );
    assert_nothing_open(&state);
    assert!(
        thread.native_thread().is_some(),
        "the native thread was not recorded"
    );
    assert!(
        env.log_lines()
            .contains(&"start_turn list the files".to_owned())
    );

    engine.shutdown().await;
    assert_eq!(still_alive(&env.logged_pids()), Vec::<i32>::new());
    assert_eq!(env.ledger_entries(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_again_with_its_id_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    create_thread(&engine).await;
    let first = send(&engine, 0, "list the files").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    let types = stored_types(&engine).await;
    let again = send(&engine, 0, "list the files").await;
    assert_eq!(again, first);
    assert_eq!(stored_types(&engine).await, types);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_messages_run_one_turn_after_another() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\nsay one\n---\nstarted\nsay two\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "first").await;
    send(&engine, 1, "second").await;
    let state = wait_phase(&engine, turn(1), TurnPhase::Completed).await;
    assert_eq!(
        state.thread().unwrap().turn(turn(0)).unwrap().phase(),
        TurnPhase::Completed
    );
    let starts: Vec<_> = env
        .log_lines()
        .into_iter()
        .filter(|l| l.starts_with("start_turn"))
        .collect();
    assert_eq!(starts, ["start_turn first", "start_turn second"]);
    engine.shutdown().await;
}
