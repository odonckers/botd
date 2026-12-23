//! The steps `ask_before` holds, as the person reads and answers them: what
//! a held escalation, worker or message is, what a held step is done as, and
//! what a call outside a turn is.

mod support;

use botd_domain::{DecisionId, InboxSource, TEXT_LIMIT, TaskPhase};
use botd_engine::AgentTool;
use serde_json::json;
use support::standing::{id_in, open_decisions, refused, tool};
use support::team::{
    ALICE, BOB, answer, inbox, member, message_bot, message_from, team, team_with, wait_entry,
    wait_task, working_task,
};
use support::{Env, state_of};

#[test]
fn fake_harness() {
    support::fake_harness();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_escalation_to_a_bot_waits_for_the_person_when_messages_to_bots_do() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let held = "[access]\nreports_to = \"alice\"\nask_before = [\"message_bot\"]\n";
    let reports_to_the_person = "[access]\nask_before = [\"message_bot\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [reports_to_the_person, held, ""]).await;

    let waiting = tool(
        &engine,
        bob,
        AgentTool::Escalate,
        json!({"kind": "blocker", "text": "Stuck on the lexer."}),
    )
    .await
    .unwrap();
    assert_eq!(waiting["waiting"], true);
    let open = open_decisions(&engine, bob).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        open[0].kind().gate().map(|g| g.tool.name()),
        Some("escalate")
    );
    assert!(
        open[0].question().contains("Stuck on the lexer.")
            && open[0].question().contains("`alice`"),
        "{}",
        open[0].question()
    );
    assert_eq!(inbox(&state_of(&engine, alice).await), []);

    // Said yes to, it reaches the manager as an escalation, once.
    let decision: DecisionId = id_in(&waiting, "decision");
    answer(&engine, bob, 60, decision, "approve").await;
    let entry = wait_entry(
        &engine,
        alice,
        "the approved escalation",
        move |e| matches!(e.source(), InboxSource::Escalation { from, .. } if from == BOB),
    )
    .await;
    assert!(
        entry.text().contains("Stuck on the lexer."),
        "{}",
        entry.text()
    );
    support::wait_no_pending_effects(&engine).await;
    let count = inbox(&state_of(&engine, alice).await)
        .iter()
        .filter(|e| matches!(e.source(), InboxSource::Escalation { .. }))
        .count();
    assert_eq!(count, 1);

    // A bot that reports to the person asks the person, a question and not
    // an approval, whatever it holds.
    tool(
        &engine,
        alice,
        AgentTool::Escalate,
        json!({"text": "Which database?"}),
    )
    .await
    .unwrap();
    let open = open_decisions(&engine, alice).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].kind().gate(), None);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_the_server_holds_for_every_bot_waits_for_the_person_whatever_a_file_says() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let talks = "[access]\ntalk_to = [\"bob\"]\n";
    let (engine, [alice, bob, _]) = team_with(&env, dir.path(), [talks, "", ""], |config| {
        config.held = vec![botd_config::value::AskStep::MessageBot];
    })
    .await;
    let waiting = message_bot(&engine, alice, "bob", "Hello.").await.unwrap();
    assert_eq!(waiting["waiting"], true);
    assert_eq!(inbox(&state_of(&engine, bob).await), []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_the_person_approved_is_started_once() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\nask_before = [\"start_worker\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    let mine = working_task(&engine, ALICE, "alice", 1).await;

    let waiting = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Port the lexer.", "task": mine}),
    )
    .await
    .unwrap();
    assert_eq!(waiting["waiting"], true);
    let workers = || async {
        support::standing::bot_state(&engine, ALICE)
            .await
            .bot()
            .and_then(|b| b.task(mine))
            .map(|t| t.workers().len())
            .unwrap()
    };
    assert_eq!(workers().await, 0);

    answer(&engine, alice, 61, id_in(&waiting, "decision"), "approve").await;
    let until = std::time::Instant::now() + support::PATIENCE;
    while workers().await == 0 {
        assert!(std::time::Instant::now() < until, "no worker was started");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(workers().await, 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_goes_out_ungated_is_never_too_long_to_approve() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let held = "[access]\ntalk_to = [\"bob\"]\nask_before = [\"message_bot\"]\n";
    let free = "[access]\ntalk_to = [\"carol\"]\n";
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), [held, free, ""]).await;
    let longest = "x".repeat(TEXT_LIMIT);

    // The longest message is delivered as it is, with or without approval.
    message_bot(&engine, bob, "carol", &longest).await.unwrap();
    let delivered = wait_entry(&engine, carol, "the longest message", |e| {
        message_from(e, BOB)
    })
    .await;
    assert!(delivered.text().contains(&longest));
    let waiting = message_bot(&engine, alice, "bob", &longest).await.unwrap();
    assert_eq!(waiting["waiting"], true);
    answer(&engine, alice, 62, id_in(&waiting, "decision"), "approve").await;
    let approved = wait_entry(&engine, bob, "the approved message", |e| {
        message_from(e, ALICE)
    })
    .await;
    assert!(approved.text().contains(&longest));

    // One character more is refused before it is held or sent.
    let over = "x".repeat(TEXT_LIMIT + 1);
    let refusal = message_bot(&engine, alice, "bob", &over).await;
    assert!(refused(&refusal, "more than"), "{refusal:?}");
    assert_eq!(open_decisions(&engine, alice).await, []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_from_a_thread_with_no_turn_follows_from_nothing_and_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\ntalk_to = [\"bob\"]\n", "", ""],
    )
    .await;
    // The standing thread has been given nothing to read, so it runs no
    // turn, and a call that seems to come from it is not one an agent made.
    let call = engine
        .call_tool(
            alice,
            AgentTool::MessageBot,
            Some(json!({"bot": "bob", "text": "Hello."})),
        )
        .await;
    assert!(refused(&call, "No turn"), "{call:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_handed_over_keeps_who_handed_it_when_the_thread_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let to_bob = "[access]\ndelegate_to = [\"bob\"]\n";
    // Bob's harness has no driver here, so its turns fail before the task
    // is read and it stays queued.
    let (engine, [alice, bob, _]) = team_with(&env, dir.path(), [to_bob, "", ""], |config| {
        config.declared[1].profile = botd_domain::ProfileId("elsewhere".to_owned());
    })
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
    let theirs: botd_domain::TaskId = id_in(&handed, "task");
    wait_task(&engine, BOB, theirs, |phase| phase == TaskPhase::Queued).await;

    // Bob moves to a harness that runs, and its new standing thread reads
    // the task as it was handed over.
    let members = [
        member(dir.path(), "alice", ALICE, to_bob),
        member(dir.path(), "bob", BOB, ""),
        member(dir.path(), "carol", support::team::CAROL, ""),
    ];
    assert!(
        engine
            .set_bots(support::standing::declared(
                &members.iter().collect::<Vec<_>>()
            ))
            .await
            .is_empty()
    );
    let new = support::standing::standing_of(&engine, BOB).await;
    assert_ne!(new, bob);
    let read = wait_entry(
        &engine,
        new,
        "the task, read again",
        move |e| matches!(e.source(), InboxSource::Task { task } if task == theirs),
    )
    .await;
    assert!(
        read.text()
            .contains("Handed to you by bot alice (step 1 of 6)"),
        "{}",
        read.text()
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_message_keeps_its_requester_across_standing_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let held = "[access]\ntalk_to = [\"bob\"]\nask_before = [\"message_bot\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, "", ""]).await;
    let waiting = message_bot(&engine, alice, "bob", "Review the patch.")
        .await
        .unwrap();
    let original: DecisionId = id_in(&waiting, "decision");
    let members = [
        botd_engine::BotDecl {
            profile: botd_domain::ProfileId("elsewhere".to_owned()),
            ..member(dir.path(), "alice", ALICE, held)
        },
        member(dir.path(), "bob", BOB, ""),
        member(dir.path(), "carol", support::team::CAROL, ""),
    ];
    assert!(
        engine
            .set_bots(support::standing::declared(
                &members.iter().collect::<Vec<_>>()
            ))
            .await
            .is_empty()
    );
    let new = support::standing::standing_of(&engine, ALICE).await;
    assert_ne!(new, alice);
    support::wait_until_on(&engine, alice, "the old thread to retire", |s| {
        s.thread().is_some_and(botd_domain::Thread::is_archived)
    })
    .await;
    support::wait_no_pending_effects(&engine).await;
    let decisions = open_decisions(&engine, new).await;
    assert_eq!(decisions.len(), 1);
    let moved = decisions[0].id();
    let (before, after) = engine
        .read(move |r| {
            Ok((
                r.required_origin_of(alice, botd_store::EventRef::DecisionRaised(original))?,
                r.required_origin_of(new, botd_store::EventRef::DecisionRaised(moved))?,
            ))
        })
        .await
        .unwrap();
    assert!(before.is_some());
    assert_eq!(before, after);
    answer(&engine, new, 107, moved, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let messages = inbox(&state_of(&engine, bob).await);
    assert_eq!(
        messages.iter().filter(|e| message_from(e, ALICE)).count(),
        1
    );
    engine.shutdown().await;
}
