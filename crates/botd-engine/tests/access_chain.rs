//! Steps between bots that follow from one another: the count each step
//! carries, the limit it ends at, and a task handed from one bot to another
//! and back.

mod support;

use botd_domain::{Attention, DecisionKind, Hops, InboxSource, TaskId, TaskPhase, TurnPhase};
use botd_engine::{AgentTool, ToolError};
use serde_json::{Value, json};
use support::standing::{
    HANGS_THREE_TIMES, bot_state, end_turn, id_in, open_decisions, refused, running_worker, tool,
};
use support::team::{
    ALICE, ALICE_TALKS_TO_BOB, BOB, CAROL, answer, inbox, message_bot, message_from, team,
    team_scripted, team_with, wait_entry, wait_in_flight, wait_task, working_task,
};
use support::{Env, state_of, wait_until_on};

#[test]
fn fake_harness() {
    support::fake_harness();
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
    assert_eq!(received.handed_from().map(|o| o.bot), Some(ALICE));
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

/// The hops of the turn `thread` has in flight.
async fn turn_hops(engine: &botd_engine::Engine, thread: botd_domain::ThreadId) -> Hops {
    state_of(engine, thread)
        .await
        .thread()
        .and_then(|t| t.in_flight_turn())
        .expect("a turn in flight")
        .hops()
}

/// Alice hands a task to bob, whose worker's turn ends, and bob reads what
/// the worker came to and tries to hand the chain on: to alice, in a message.
/// The answer is that of the message, and the hops the worker's result and
/// the turn that read it carried are the ones asked for.
async fn bob_answers_through_a_worker(max_hops: u32) -> (Result<Value, ToolError>, [Hops; 4]) {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let to_bob = "[access]\ndelegate_to = [\"bob\"]\n";
    let to_alice = "[access]\ntalk_to = [\"alice\"]\n";
    let (engine, [alice, bob, _]) = team_scripted(
        &env,
        dir.path(),
        [to_bob, to_alice, ""],
        HANGS_THREE_TIMES,
        |config| config.max_hops = Hops::new(max_hops),
    )
    .await;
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
    wait_task(&engine, BOB, theirs, |phase| phase == TaskPhase::Working).await;
    let first = wait_until_on(&engine, bob, "bob's first turn", |s| {
        s.thread().and_then(|t| t.in_flight_turn()).is_some()
    })
    .await;
    let original = first.thread().unwrap().in_flight_turn().unwrap();
    let bob_first = original.hops();

    // Bob starts a worker, and its turn ends.
    let worker = running_worker(&engine, bob, theirs).await;
    let worker_first = turn_hops(&engine, worker).await;
    end_turn(&engine, worker).await;
    let result = wait_entry(&engine, bob, "the worker's result", |e| {
        matches!(e.source(), InboxSource::WorkerResult { .. })
    })
    .await;

    // Bob reads the result in a turn of its own, and answers alice.
    end_turn(&engine, bob).await;
    let next = wait_until_on(&engine, bob, "bob to read the worker's result", |s| {
        s.thread()
            .and_then(|t| t.in_flight_turn())
            .is_some_and(|turn| {
                turn.id() != original.id()
                    && turn.phase() == TurnPhase::Running
                    && turn.carries() == Some(result.id())
            })
    })
    .await;
    let bob_next = next.thread().unwrap().in_flight_turn().unwrap().hops();
    let answer = engine
        .call_tool(
            bob,
            AgentTool::MessageBot,
            Some(json!({"bot": "alice", "text": "Ported."})),
        )
        .await;
    engine.shutdown().await;
    (answer, [bob_first, worker_first, result.hops(), bob_next])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chain_that_goes_through_a_worker_still_ends_at_max_hops() {
    // Bob took the task at one hop, its worker was started in that turn, the
    // worker's result carries the worker's turn, and the turn that reads it
    // is one hop from alice: the count is never started over.
    let (stopped, hops) = bob_answers_through_a_worker(1).await;
    assert_eq!(hops, [Hops::new(1); 4]);
    assert!(refused(&stopped, "max_hops"), "{stopped:?}");

    // With room for one more, the same answer goes out, so the refusal above
    // is the limit and nothing else.
    let (allowed, hops) = bob_answers_through_a_worker(2).await;
    assert_eq!(hops, [Hops::new(1); 4]);
    assert!(allowed.is_ok(), "{allowed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn internal_hand_off_requires_both_messaging_grants_and_delegation() {
    use botd_config::value::ContactMode;
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let sender = "[access]\ntalk_to=['bob']\ndelegate_to=['bob']";
    let grouped = "[access]\ntalk_to=['all']\ndelegate_to=['bob']";
    let (engine, [alice, _, carol]) =
        team_with(&env, dir.path(), [sender, "", grouped], |config| {
            let target = &mut config.declared[1];
            target.contact = ContactMode::Internal;
            target.internal_senders = vec![ALICE, CAROL];
        })
        .await;
    let request = json!({"bot":"bob","brief":"handoff"});
    assert!(
        tool(&engine, carol, AgentTool::HandOffTask, request.clone())
            .await
            .is_err()
    );
    let ack = tool(&engine, alice, AgentTool::HandOffTask, request)
        .await
        .unwrap();
    let task: TaskId = id_in(&ack, "task");
    wait_task(&engine, BOB, task, |phase| phase == TaskPhase::Working).await;
    engine.shutdown().await;
}
