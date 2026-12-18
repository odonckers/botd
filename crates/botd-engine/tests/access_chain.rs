//! Steps between bots that follow from one another: the count each step
//! carries, the limit it ends at, and a task handed from one bot to another
//! and back.

mod support;

use botd_domain::{Attention, DecisionKind, Hops, InboxSource, TaskId, TaskPhase};
use botd_engine::AgentTool;
use serde_json::json;
use support::standing::{bot_state, id_in, open_decisions, refused, tool};
use support::team::{
    ALICE, ALICE_TALKS_TO_BOB, BOB, CAROL, answer, inbox, message_bot, message_from, team,
    team_with, wait_entry, wait_in_flight, wait_task, working_task,
};
use support::{Env, state_of};

#[test]
fn fake_provider() {
    support::fake_provider();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chain_of_steps_stops_at_max_hops_and_tells_the_person_once() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let to_bob = ALICE_TALKS_TO_BOB;
    let to_carol = "[access]\ntalk_to = [\"carol\"]\n";
    let to_alice = "[access]\ntalk_to = [\"alice\"]\n";
    let (engine, [alice, bob, carol]) =
        team_with(&env, dir.path(), [to_bob, to_carol, to_alice], |config| {
            config.max_hops = Hops::new(2);
        })
        .await;

    // Step one, taken in no chain, and step two, taken in a turn it started.
    message_bot(&engine, alice, "bob", "One.").await.unwrap();
    wait_in_flight(&engine, bob).await;
    message_bot(&engine, bob, "carol", "Two.").await.unwrap();
    let entry = wait_entry(&engine, carol, "step two", |e| message_from(e, BOB)).await;
    assert_eq!(entry.source(), InboxSource::BotMessage { from: BOB });
    assert_eq!(entry.hops(), Hops::new(2));
    wait_in_flight(&engine, carol).await;

    // Step three would pass the limit.
    let third = message_bot(&engine, carol, "alice", "Three.").await;
    assert!(refused(&third, "max_hops"), "{third:?}");
    let open = open_decisions(&engine, carol).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        *open[0].kind(),
        DecisionKind::Attention {
            cause: Attention::HopLimit { bot: CAROL }
        }
    );
    // Another refusal while it is open raises no second item.
    let again = message_bot(&engine, carol, "alice", "Three again.").await;
    assert!(refused(&again, "max_hops"), "{again:?}");
    assert_eq!(open_decisions(&engine, carol).await.len(), 1);
    assert!(
        inbox(&state_of(&engine, alice).await)
            .iter()
            .all(|e| !message_from(e, CAROL))
    );

    // The person dismisses it, and the next time raises it again.
    answer(&engine, carol, 40, open[0].id(), "ok").await;
    assert_eq!(open_decisions(&engine, carol).await, []);
    let later = message_bot(&engine, carol, "alice", "Three later.").await;
    assert!(refused(&later, "max_hops"), "{later:?}");
    assert_eq!(open_decisions(&engine, carol).await.len(), 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_handed_to_a_bot_comes_back_with_its_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let to_bob = "[access]\ndelegate_to = [\"bob\"]\n";
    let to_alice = "[access]\ndelegate_to = [\"alice\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [to_bob, to_alice, ""]).await;
    let mine = working_task(&engine, ALICE, "alice", 1).await;

    let handed = tool(
        &engine,
        alice,
        AgentTool::HandOffTask,
        json!({"bot": "bob", "brief": "Port the lexer.", "task": mine}),
    )
    .await
    .unwrap();
    let theirs: TaskId = id_in(&handed, "task");

    // Bob has the task as its own, and reads where it came from.
    wait_task(&engine, BOB, theirs, |phase| phase == TaskPhase::Working).await;
    let received = bot_state(&engine, BOB)
        .await
        .bot()
        .and_then(|b| b.task(theirs))
        .cloned()
        .unwrap();
    assert_eq!(received.origin().map(|o| o.bot), Some(ALICE));
    assert_eq!(received.hops(), Hops::new(1));
    let read = wait_entry(
        &engine,
        bob,
        "the task",
        move |e| matches!(e.source(), InboxSource::Task { task } if task == theirs),
    )
    .await;
    assert!(
        read.text()
            .contains("Handed to you by bot alice (step 1 of "),
        "{}",
        read.text()
    );
    assert!(read.text().contains("Port the lexer."), "{}", read.text());

    // Alice's task waits for it, and bob may not hand it straight back.
    let early = tool(
        &engine,
        alice,
        AgentTool::ReportTask,
        json!({"task": mine, "report": "done", "text": "All done."}),
    )
    .await;
    assert!(refused(&early, "handed off"), "{early:?}");
    let back = tool(
        &engine,
        bob,
        AgentTool::HandOffTask,
        json!({"bot": "alice", "brief": "Port it back."}),
    )
    .await;
    assert!(refused(&back, "loop"), "{back:?}");

    // Its outcome returns to the bot that handed it over.
    tool(
        &engine,
        bob,
        AgentTool::ReportTask,
        json!({"task": theirs, "report": "done", "text": "Ported."}),
    )
    .await
    .unwrap();
    let told = wait_entry(
        &engine,
        alice,
        "the outcome",
        move |e| matches!(e.source(), InboxSource::HandedOff { handed, .. } if handed == theirs),
    )
    .await;
    assert!(told.text().contains("Ported."), "{}", told.text());
    let closed = tool(
        &engine,
        alice,
        AgentTool::ReportTask,
        json!({"task": mine, "report": "done", "text": "All done."}),
    )
    .await;
    assert!(closed.is_ok(), "{closed:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_handed_only_to_a_bot_its_file_names() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\ndelegate_to = [\"bob\"]\n", "", ""],
    )
    .await;
    let denied = tool(
        &engine,
        alice,
        AgentTool::HandOffTask,
        json!({"bot": "carol", "brief": "Do a thing."}),
    )
    .await;
    assert!(refused(&denied, "No bot you can reach"), "{denied:?}");
    assert_eq!(
        bot_state(&engine, ALICE)
            .await
            .bot()
            .unwrap()
            .handed()
            .len(),
        0
    );
    engine.shutdown().await;
}
