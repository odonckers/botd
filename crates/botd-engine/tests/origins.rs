//! Who each event names as its author and whom it acts for, through a real
//! store and the fake provider, read back the way a person reads it: from
//! the activity log, filtered by author.
//!
//! The author of a row is never in the chain it acts for, and the chain
//! follows the message a turn answers: a hand-off from the person to alice to
//! bob reads `owen`, then `owen, alice`, a worker keeps the chain of the task
//! it works, and a request that arrives while a turn runs does not change
//! whom that turn works for.

mod support;

use botd_domain::{ActivityAnswer, ActivityFilter, ActivityQuery, ActivityRow, ThreadId};
use botd_engine::{ActivityViewer, AgentTool, Engine};
use botd_store::testing::origin;
use serde_json::json;
use support::standing::{id_in, running_worker, tool};
use support::team::{
    ALICE, ALICE_TALKS_TO_BOB, BOB, message_bot, message_from, team, wait_entry, working_task,
};
use support::{Env, PATIENCE, create_thread, send, wait_until_on};

#[test]
fn fake_provider() {
    support::fake_provider();
}

/// The rows of the kinds `kind` (`*` for any run) written by `from`, as the
/// log answers, once everything recorded is written.
async fn rows(engine: &Engine, from: &str, kind: &str) -> Vec<ActivityRow> {
    assert!(engine.flush_steps(PATIENCE).await, "the steps were written");
    let query = ActivityQuery::Filter(Box::new(ActivityFilter {
        from: Some(from.parse().unwrap()),
        kind: vec![kind.to_owned()],
        ..ActivityFilter::default()
    }));
    match engine
        .read_activity(ActivityViewer::Admin, query)
        .await
        .unwrap()
    {
        ActivityAnswer::Rows { rows, .. } => rows,
        other => panic!("not rows: {other:?}"),
    }
}

/// The people and bots a row's origin acts for.
fn acts_for(row: &ActivityRow) -> Vec<&str> {
    row.origin["on_behalf_of"]
        .as_array()
        .unwrap_or_else(|| panic!("a chain in {}", row.origin))
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect()
}

fn via(row: &ActivityRow) -> &str {
    row.origin["via"]["type"].as_str().unwrap()
}

/// No row the log holds has its author in its own chain, or the daemon in
/// any chain.
async fn assert_nobody_acts_for_themselves(engine: &Engine, authors: &[&str]) {
    for author in authors {
        for row in rows(engine, author, "*").await {
            let chain = acts_for(&row);
            assert!(
                !chain.contains(author),
                "{author} in its own chain: {row:?}"
            );
            assert!(
                chain.iter().all(|a| !a.starts_with("botd@")),
                "the daemon is in a chain: {row:?}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_a_person_types_names_the_person_on_their_device() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\ncomplete\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "Hello.").await;

    let queued = rows(&engine, "owen@test", "event.turn_queued").await;
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(
        queued[0].origin["via"],
        json!({"type": "device", "device": "local"})
    );
    assert_eq!(acts_for(&queued[0]), Vec::<&str>::new());
    // The thread's creation is the person's too.
    assert_eq!(
        rows(&engine, "owen@test", "event.thread_created")
            .await
            .len(),
        1
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_message_names_the_sending_bot_acting_for_the_person_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [ALICE_TALKS_TO_BOB, "", ""]).await;

    message_bot(&engine, alice, "bob", "Hello Bob.")
        .await
        .unwrap();
    wait_entry(&engine, bob, "the message", |e| message_from(e, ALICE)).await;

    let sent = rows(&engine, "alice@test", "event.inbox_queued").await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(via(&sent[0]), "tool");
    assert_eq!(acts_for(&sent[0]), ["owen@test"]);
    assert_nobody_acts_for_themselves(&engine, &["alice@test", "bob@test"]).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_author_a_tool_call_claims_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [ALICE_TALKS_TO_BOB, "", ""]).await;

    let call = json!({
        "bot": "bob",
        "text": "Hello Bob.",
        "origin": {"author": "owen@test", "via": {"type": "daemon"}},
        "author": "owen@test",
        "on_behalf_of": ["mallory@evil"],
    });
    tool(&engine, alice, AgentTool::MessageBot, call)
        .await
        .unwrap();
    wait_entry(&engine, bob, "the message", |e| message_from(e, ALICE)).await;

    let sent = rows(&engine, "alice@test", "event.inbox_queued").await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(acts_for(&sent[0]), ["owen@test"]);
    assert_eq!(rows(&engine, "mallory@evil", "*").await.len(), 0);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_a_person_files_is_theirs_and_its_work_acts_for_them() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [..]) = team(&env, dir.path(), ["", "", ""]).await;
    working_task(&engine, ALICE, "alice", 1).await;

    let by_owen = |kind: &'static str| {
        let engine = engine.clone();
        async move { rows(&engine, "owen@test", kind).await }
    };
    let submitted = by_owen("event.task_submitted").await;
    assert_eq!((submitted.len(), via(&submitted[0])), (1, "device"));
    assert_eq!(by_owen("event.inbox_queued").await.len(), 1);
    // The daemon starts the work for the person, and the agent's own
    // output is the bot's, acting for the person.
    let started = rows(&engine, "botd@test", "event.turn_queued").await;
    assert_eq!(acts_for(&started[0]), ["owen@test"]);
    assert_eq!(via(&started[0]), "daemon");
    let running = rows(&engine, "alice@test", "event.turn_running").await;
    assert_eq!(via(&running[0]), "provider");
    assert_eq!(acts_for(&running[0]), ["owen@test"]);
    assert_nobody_acts_for_themselves(&engine, &["alice@test", "botd@test"]).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_handed_from_the_person_to_alice_to_bob_keeps_the_whole_chain() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let to_bob = "[access]\ndelegate_to = [\"bob\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [to_bob, "", ""]).await;
    let mine = working_task(&engine, ALICE, "alice", 1).await;

    let handed = tool(
        &engine,
        alice,
        AgentTool::HandOffTask,
        json!({"bot": "bob", "brief": "Port the lexer.", "task": mine}),
    )
    .await
    .unwrap();
    let theirs: botd_domain::TaskId = id_in(&handed, "task");
    support::team::wait_task(&engine, BOB, theirs, |p| {
        p == botd_domain::TaskPhase::Working
    })
    .await;
    wait_until_on(&engine, bob, "bob's turn", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;

    // Alice handed it over for the person.
    let sent = rows(&engine, "alice@test", "event.task_received").await;
    assert!(
        sent.iter().all(|r| acts_for(r) == ["owen@test"]),
        "{sent:?}"
    );
    // The daemon starts bob's turn for both of them, and what bob's agent
    // writes after it acts for both, bob in neither.
    let turn = rows(&engine, "botd@test", "event.turn_queued").await;
    let bobs = turn
        .iter()
        .find(|r| acts_for(r).contains(&"alice@test"))
        .unwrap_or_else(|| panic!("a turn started for the hand-off: {turn:?}"));
    assert_eq!(acts_for(bobs), ["owen@test", "alice@test"]);
    let running = rows(&engine, "bob@test", "event.turn_running").await;
    assert_eq!(running.len(), 1, "{running:?}");
    assert_eq!(via(&running[0]), "provider");
    assert_eq!(acts_for(&running[0]), ["owen@test", "alice@test"]);
    assert_nobody_acts_for_themselves(&engine, &["alice@test", "bob@test", "botd@test"]).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_keeps_the_chain_of_the_task_it_works() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 1).await;
    let worker: ThreadId = running_worker(&engine, alice, task).await;

    // The turn is in flight before the provider reports it running.
    let mut running = rows(&engine, "alice@test", "event.turn_running").await;
    for _ in 0..100 {
        if running
            .iter()
            .any(|r| r.thread.as_deref() == Some(&worker.to_string()))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        running = rows(&engine, "alice@test", "event.turn_running").await;
    }
    let on_worker: Vec<_> = running
        .iter()
        .filter(|r| r.thread.as_deref() == Some(&worker.to_string()))
        .collect();
    assert_eq!(on_worker.len(), 1, "{running:?}");
    assert_eq!(via(on_worker[0]), "provider");
    assert_eq!(acts_for(on_worker[0]), ["owen@test"]);
    // The daemon starts the worker for the person through alice, who
    // started it. What the worker's agent then writes is alice's, for the
    // person: alice is the author, so she is not in her own chain.
    let started = rows(&engine, "botd@test", "event.turn_queued").await;
    assert!(
        started
            .iter()
            .any(|r| r.thread.as_deref() == Some(&worker.to_string())
                && acts_for(r) == ["owen@test", "alice@test"]),
        "{started:?}"
    );
    assert_nobody_acts_for_themselves(&engine, &["alice@test", "botd@test"]).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_arrives_mid_turn_does_not_change_whom_the_turn_works_for() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let tables = [
        "[access]\ntalk_to = [\"carol\"]\n",
        "[access]\ntalk_to = [\"alice\"]\n",
        "",
    ];
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), tables).await;

    // The person's turn on alice is running, and bob's message waits behind it.
    support::standing::in_turn(&engine, alice).await;
    message_bot(&engine, bob, "alice", "Psst.").await.unwrap();
    wait_entry(&engine, alice, "bob's message", |e| message_from(e, BOB)).await;

    // What alice does in the person's turn is still for the person alone.
    message_bot(&engine, alice, "carol", "Done.").await.unwrap();
    wait_entry(&engine, carol, "alice's message", |e| {
        message_from(e, ALICE)
    })
    .await;
    let sent = rows(&engine, "alice@test", "event.inbox_queued").await;
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(acts_for(&sent[0]), ["owen@test"], "{sent:?}");
    assert_nobody_acts_for_themselves(&engine, &["alice@test", "bob@test"]).await;
    let _ = origin();
    engine.shutdown().await;
}
