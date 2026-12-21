//! What a bot may reach, through a real store and the fake harness: the
//! tools that message a bot and take a question to a manager, the steps
//! `ask_before` holds for the person, and what a bot may read of the log.
//! Each is checked against the bot files as they are when the call arrives.

mod support;

use botd_domain::{DecisionId, Hops, InboxSource, TaskId, ThreadId};
use botd_engine::{ActivityViewer, AgentTool, BotsConfig, ToolError};
use serde_json::{Value, json};
use support::standing::{declared, id_in, open_decisions, refused, running_worker, tool};
use support::team::{
    ALICE, ALICE_TALKS_TO_BOB, BOB, CAROL, answer, inbox, member, message_bot, message_from, steps,
    team, wait_entry, working_task,
};
use support::{Env, state_of};

#[test]
fn fake_harness() {
    support::fake_harness();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_messages_the_bots_its_file_names_and_no_others() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [ALICE_TALKS_TO_BOB, "", ""]).await;

    let sent = message_bot(&engine, alice, "bob", "Hello Bob.")
        .await
        .unwrap();
    assert_eq!(sent["queued"], true);
    let entry = wait_entry(&engine, bob, "the message", |e| message_from(e, ALICE)).await;
    assert_eq!(entry.source(), InboxSource::BotMessage { from: ALICE });
    assert_eq!(entry.hops(), Hops::new(1));
    assert!(
        entry.text().starts_with("Message from bot alice"),
        "{}",
        entry.text()
    );
    assert!(entry.text().contains("Hello Bob."), "{}", entry.text());
    // The same call again in the same turn is the same message.
    message_bot(&engine, alice, "bob", "Hello Bob.")
        .await
        .unwrap();
    let state = state_of(&engine, bob).await;
    assert_eq!(
        inbox(&state)
            .iter()
            .filter(|e| message_from(e, ALICE))
            .count(),
        1
    );

    // A bot that exists and is not reached is told what a bot that does not
    // exist is told, and the log keeps the reason.
    let not_named = message_bot(&engine, alice, "carol", "Hello Carol.").await;
    assert!(refused(&not_named, "No bot you can reach"), "{not_named:?}");
    let nobody = message_bot(&engine, alice, "dave", "Hello?").await;
    assert_eq!(
        format!("{not_named:?}").replace("carol", "dave"),
        format!("{nobody:?}")
    );
    let itself = message_bot(&engine, alice, "alice", "Hi.").await;
    assert!(refused(&itself, "itself"), "{itself:?}");
    let blank = message_bot(&engine, alice, "bob", " ").await;
    assert!(matches!(blank, Err(ToolError::Refused(_))), "{blank:?}");

    // The refusal is a step of the log, and says which key would allow it.
    let refusals = steps(&engine, &env, "bot.access_refused").await;
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("talk_to"), "{refusals:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_may_answer_a_message_it_was_sent_and_only_that_bot() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), [ALICE_TALKS_TO_BOB, "", ""]).await;
    message_bot(&engine, alice, "bob", "A question.")
        .await
        .unwrap();
    let entry = wait_entry(&engine, bob, "the message", |e| message_from(e, ALICE)).await;

    let unasked = message_bot(&engine, bob, "alice", "An answer.").await;
    assert!(refused(&unasked, "No bot you can reach"), "{unasked:?}");
    let wrong_bot = tool(
        &engine,
        carol,
        AgentTool::MessageBot,
        json!({"bot": "alice", "text": "I read it too.", "reply_to": entry.id()}),
    )
    .await;
    assert!(
        matches!(wrong_bot, Err(ToolError::Refused(_))),
        "{wrong_bot:?}"
    );
    // Nor may bob take someone else's message as its own.
    let answered = tool(
        &engine,
        bob,
        AgentTool::MessageBot,
        json!({"bot": "alice", "text": "An answer.", "reply_to": entry.id()}),
    )
    .await;
    assert!(answered.is_ok(), "{answered:?}");
    wait_entry(&engine, alice, "the answer", |e| message_from(e, BOB)).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_with_no_access_table_reaches_no_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;

    let message = message_bot(&engine, alice, "bob", "Hi.").await;
    assert!(refused(&message, "No bot you can reach"), "{message:?}");
    let handed = tool(
        &engine,
        alice,
        AgentTool::HandOffTask,
        json!({"bot": "bob", "brief": "Do a thing."}),
    )
    .await;
    assert!(refused(&handed, "No bot you can reach"), "{handed:?}");
    let created = tool(
        &engine,
        alice,
        AgentTool::CreateBot,
        json!({"name": "scout", "instructions": "Scout."}),
    )
    .await;
    assert!(refused(&created, "create_bots"), "{created:?}");

    // Bots it may not reach are not listed, so the list tells nothing of
    // which bots exist.
    let listed = tool(&engine, alice, AgentTool::ListBots, json!({}))
        .await
        .unwrap();
    assert_eq!(listed["bots"], json!([]));
    assert_eq!(listed["you"]["name"], "alice");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_bots_listed_show_what_the_caller_may_do_with_each() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let boss =
        "[access]\ntalk_to = [\"reports\"]\ndelegate_to = [\"reports\"]\noversee = \"reports\"\n";
    let report = "[access]\nreports_to = \"alice\"\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [boss, report, ""]).await;

    let listed = tool(&engine, alice, AgentTool::ListBots, json!({}))
        .await
        .unwrap();
    let may = |listing: &Value, name: &str| -> Option<Value> {
        listing["bots"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["name"] == name)
            .map(|b| b["may"].clone())
    };
    assert_eq!(
        may(&listed, "bob"),
        Some(json!(["message", "hand_off", "oversee"]))
    );
    assert_eq!(may(&listed, "carol"), None);
    assert_eq!(listed["you"]["reports_to"], Value::Null);

    let from_bob = tool(&engine, bob, AgentTool::ListBots, json!({}))
        .await
        .unwrap();
    // Its manager may be taken a question, and told about a task they share.
    assert_eq!(
        may(&from_bob, "alice"),
        Some(json!(["message_about_task", "escalate"]))
    );
    assert_eq!(may(&from_bob, "carol"), None);
    assert_eq!(from_bob["you"]["reports_to"], "alice");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_may_not_reach_another_bot() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\ntalk_to = [\"bob\"]\ndelegate_to = [\"bob\"]\ncreate_bots = \"yes\"\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 1).await;
    let worker = running_worker(&engine, alice, task).await;

    let calls = [
        (AgentTool::ListBots, json!({})),
        (AgentTool::MessageBot, json!({"bot": "bob", "text": "Hi."})),
        (
            AgentTool::HandOffTask,
            json!({"bot": "bob", "brief": "Do a thing."}),
        ),
        (
            AgentTool::Escalate,
            json!({"kind": "question", "text": "Hi."}),
        ),
        (
            AgentTool::CreateBot,
            json!({"name": "scout", "instructions": "Scout."}),
        ),
    ];
    for (which, arguments) in calls {
        let result = tool(&engine, worker, which, arguments).await;
        assert!(
            refused(&result, "Only the bot's own thread"),
            "{}: {result:?}",
            which.name()
        );
    }
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_goes_to_the_manager_or_to_the_person() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let report = "[access]\nreports_to = \"alice\"\n";
    let muted = "[access]\nreports_to = \"alice\"\nescalate = false\n";
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), ["", report, muted]).await;

    let escalated = tool(
        &engine,
        bob,
        AgentTool::Escalate,
        json!({"kind": "question", "text": "Which branch?"}),
    )
    .await
    .unwrap();
    assert_eq!(escalated["to"], "alice");
    let entry = wait_entry(
        &engine,
        alice,
        "the escalation",
        move |e| matches!(e.source(), InboxSource::Escalation { from, .. } if from == BOB),
    )
    .await;
    assert!(
        entry.text().contains("Escalation (question) from bot bob"),
        "{}",
        entry.text()
    );
    assert!(entry.text().contains("Which branch?"), "{}", entry.text());

    // The kind is a question when left out, and a task must be the bot's own.
    let default_kind = tool(
        &engine,
        bob,
        AgentTool::Escalate,
        json!({"text": "And the tests?"}),
    )
    .await;
    assert!(default_kind.is_ok(), "{default_kind:?}");
    let foreign = tool(
        &engine,
        bob,
        AgentTool::Escalate,
        json!({"text": "About what?", "task": TaskId::from_u128(0xdead)}),
    )
    .await;
    assert!(refused(&foreign, "open tasks"), "{foreign:?}");

    let muted_call = tool(
        &engine,
        carol,
        AgentTool::Escalate,
        json!({"kind": "blocker", "text": "Stuck."}),
    )
    .await;
    assert!(refused(&muted_call, "escalate"), "{muted_call:?}");

    // A bot that reports to the person asks the person.
    tool(
        &engine,
        alice,
        AgentTool::Escalate,
        json!({"kind": "question", "text": "Which database?"}),
    )
    .await
    .unwrap();
    let open = open_decisions(&engine, alice).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(open[0].question().contains("Which database?"));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_ask_before_holds_waits_for_the_person_and_is_done_on_approval() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\ntalk_to = [\"bob\"]\nask_before = [\"message_bot\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [table, "", ""]).await;

    let held = message_bot(&engine, alice, "bob", "Ship the build.")
        .await
        .unwrap();
    assert_eq!(held["waiting"], true);
    let decision: DecisionId = id_in(&held, "decision");
    // The same call again is the same approval, and nothing was sent.
    let again = message_bot(&engine, alice, "bob", "Ship the build.")
        .await
        .unwrap();
    assert_eq!(id_in::<DecisionId>(&again, "decision"), decision);
    let open = open_decisions(&engine, alice).await;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].options(), ["approve", "deny"]);
    assert_eq!(
        open[0].kind().gate().map(|g| g.tool.name()),
        Some("message_bot")
    );
    assert!(
        open[0].question().contains("Ship the build."),
        "{}",
        open[0].question()
    );
    assert_eq!(inbox(&state_of(&engine, bob).await), []);

    answer(&engine, alice, 50, decision, "approve").await;
    let sent = wait_entry(&engine, bob, "the approved message", |e| {
        message_from(e, ALICE)
    })
    .await;
    assert!(sent.text().contains("Ship the build."), "{}", sent.text());
    let told = wait_entry(
        &engine,
        alice,
        "what came of it",
        move |e| matches!(e.source(), InboxSource::Answer { decision: d } if d == decision),
    )
    .await;
    assert!(
        told.text().contains("The person approved your step"),
        "{}",
        told.text()
    );
    // One message, however often it is tried again.
    support::wait_no_pending_effects(&engine).await;
    let count = inbox(&state_of(&engine, bob).await)
        .iter()
        .filter(|e| message_from(e, ALICE))
        .count();
    assert_eq!(count, 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_step_is_never_done_and_the_thread_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\ntalk_to = [\"bob\"]\nask_before = [\"message_bot\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [table, "", ""]).await;
    let held = message_bot(&engine, alice, "bob", "Ship the build.")
        .await
        .unwrap();
    let decision: DecisionId = id_in(&held, "decision");

    answer(&engine, alice, 51, decision, "deny").await;
    let told = wait_entry(
        &engine,
        alice,
        "the denial",
        move |e| matches!(e.source(), InboxSource::Answer { decision: d } if d == decision),
    )
    .await;
    assert!(told.text().contains("did not approve"), "{}", told.text());
    assert!(told.text().contains("Nothing was done"), "{}", told.text());
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(inbox(&state_of(&engine, bob).await), []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_step_is_checked_against_the_files_as_they_are_then() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\ntalk_to = [\"bob\"]\nask_before = [\"message_bot\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [table, "", ""]).await;
    let held = message_bot(&engine, alice, "bob", "Ship the build.")
        .await
        .unwrap();
    let decision: DecisionId = id_in(&held, "decision");

    // The person narrows alice's file before saying yes.
    let narrowed = [
        member(
            dir.path(),
            "alice",
            ALICE,
            "[access]\nask_before = [\"message_bot\"]\n",
        ),
        member(dir.path(), "bob", BOB, ""),
        member(dir.path(), "carol", CAROL, ""),
    ];
    assert!(
        engine
            .set_bots(declared(&narrowed.iter().collect::<Vec<_>>()))
            .await
            .is_empty()
    );
    answer(&engine, alice, 52, decision, "approve").await;
    let told = wait_entry(
        &engine,
        alice,
        "what came of it",
        move |e| matches!(e.source(), InboxSource::Answer { decision: d } if d == decision),
    )
    .await;
    assert!(told.text().contains("could not be done"), "{}", told.text());
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(inbox(&state_of(&engine, bob).await), []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_reads_the_log_as_itself_only_when_it_oversees_bots() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let boss = "[access]\noversee = \"reports\"\n";
    let report = "[access]\nreports_to = \"alice\"\n";
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), [boss, report, ""]).await;

    assert_eq!(
        engine.activity_viewer(alice).await,
        ActivityViewer::Bot {
            bot: ALICE.to_string(),
            oversees: vec![BOB.to_string()],
        }
    );
    // Bob and carol oversee none, so each reads its own thread.
    assert_eq!(
        engine.activity_viewer(bob).await,
        ActivityViewer::Session(bob)
    );
    assert_eq!(
        engine.activity_viewer(carol).await,
        ActivityViewer::Session(carol)
    );
    // So does a worker of the bot that oversees, and a thread of no bot.
    let task = working_task(&engine, ALICE, "alice", 1).await;
    let worker = running_worker(&engine, alice, task).await;
    assert_eq!(
        engine.activity_viewer(worker).await,
        ActivityViewer::Session(worker)
    );
    let session = ThreadId::from_u128(0x5e55);
    assert_eq!(
        engine.activity_viewer(session).await,
        ActivityViewer::Session(session)
    );

    // The reach is read from the file as it is: a bot that no longer
    // oversees reads its own thread.
    let narrowed = [
        member(dir.path(), "alice", ALICE, ""),
        member(dir.path(), "bob", BOB, report),
        member(dir.path(), "carol", CAROL, ""),
    ];
    assert!(
        engine
            .set_bots(declared(&narrowed.iter().collect::<Vec<_>>()))
            .await
            .is_empty()
    );
    assert_eq!(
        engine.activity_viewer(alice).await,
        ActivityViewer::Session(alice)
    );
    engine.shutdown().await;
}

/// Tells the engine the members `tables` describe, as the bots `alice`, `bob`
/// and `carol` in that order, and the names of the files that could not be
/// read.
async fn declare_except(
    engine: &botd_engine::Engine,
    root: &std::path::Path,
    tables: [&str; 3],
    broken: &[&str],
) {
    let all = [
        member(root, "alice", ALICE, tables[0]),
        member(root, "bob", BOB, tables[1]),
        member(root, "carol", CAROL, tables[2]),
    ];
    let config = BotsConfig {
        broken: broken
            .iter()
            .map(|name| botd_domain::BotName::new(name).unwrap())
            .collect(),
        ..declared(
            &all.iter()
                .filter(|b| !broken.contains(&b.name.as_str()))
                .collect::<Vec<_>>(),
        )
    };
    assert!(engine.set_bots(config).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_whose_file_cannot_be_read_keeps_its_place_and_loses_its_reach() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\ntalk_to = [\"bob\"]\ncreate_bots = \"yes\"\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [table, "", ""]).await;
    message_bot(&engine, alice, "bob", "Before.").await.unwrap();
    wait_entry(&engine, bob, "the message", |e| message_from(e, ALICE)).await;

    // Alice's file is edited into one that does not load. She is still the
    // bot she was, and may do none of what her last file let her.
    declare_except(&engine, dir.path(), [table, "", ""], &["alice"]).await;
    let after = message_bot(&engine, alice, "bob", "After.").await;
    assert!(refused(&after, "No bot you can reach"), "{after:?}");
    let made = tool(
        &engine,
        alice,
        AgentTool::CreateBot,
        json!({"name": "scout", "instructions": "x"}),
    )
    .await;
    assert!(refused(&made, "create_bots"), "{made:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reporting_loop_through_a_file_that_cannot_be_read_is_cut_at_that_file() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    // Bob reports to alice, and alice to the person.
    let under = "[access]\nreports_to = \"alice\"\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), ["", under, ""]).await;

    // Alice's file now says she reports to bob, and she may talk to her
    // team, and bob's file stops loading, so its last line, under alice,
    // closes the loop. It is the line of the file nobody can read that is
    // cut: bob is not alice's to talk to, and is above her.
    let over = "[access]\nreports_to = \"bob\"\ntalk_to = [\"team\"]\n";
    declare_except(&engine, dir.path(), [over, under, ""], &["bob"]).await;
    let team_talk = message_bot(&engine, alice, "bob", "Hello, team.").await;
    assert!(
        refused(&team_talk, "not in your `talk_to`"),
        "{team_talk:?}"
    );

    // She still reports to him, and an escalation reaches him.
    let escalated = tool(
        &engine,
        alice,
        AgentTool::Escalate,
        json!({"text": "Over to you."}),
    )
    .await
    .unwrap();
    assert_eq!(escalated["to"], "bob");
    wait_entry(
        &engine,
        bob,
        "the escalation",
        move |e| matches!(e.source(), InboxSource::Escalation { from, .. } if from == ALICE),
    )
    .await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn internal_needs_an_individual_grant_on_both_sides_even_for_a_reply() {
    use botd_config::value::ContactMode;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let env = Env::new(root);
    let group = "[access]\ntalk_to=['all']\ndelegate_to=['all']\nreports_to='bob'";
    let (engine, [alice, bob, carol]) = team(
        &env,
        root,
        [group, "[access]\ntalk_to=['alice']", ALICE_TALKS_TO_BOB],
    )
    .await;
    message_bot(&engine, bob, "alice", "question")
        .await
        .unwrap();
    let question = wait_entry(&engine, alice, "question", |e| message_from(e, BOB)).await;
    let grouped = member(root, "alice", ALICE, group);
    let other = member(root, "carol", CAROL, ALICE_TALKS_TO_BOB);
    let mut target = member(root, "bob", BOB, "");
    target.contact = ContactMode::Internal;
    target.internal_senders = vec![ALICE];
    engine
        .set_bots(declared(&[&grouped, &other, &target]))
        .await;
    assert_eq!(engine.contact_bots(Some("bob")).len(), 0);
    assert!(
        message_bot(&engine, alice, "bob", "group only")
            .await
            .is_err()
    );
    assert!(
        message_bot(&engine, carol, "bob", "not individually approved")
            .await
            .is_err()
    );
    assert!(
        tool(
            &engine,
            alice,
            AgentTool::Escalate,
            json!({"text":"via manager"})
        )
        .await
        .is_err()
    );
    let reply = tool(
        &engine,
        alice,
        AgentTool::MessageBot,
        json!({"bot":"bob","text":"answer","reply_to":question.id()}),
    )
    .await;
    assert!(reply.is_err(), "{reply:?}");
    let sender = member(root, "alice", ALICE, ALICE_TALKS_TO_BOB);
    engine.set_bots(declared(&[&sender, &target])).await;
    message_bot(&engine, alice, "bob", "approved")
        .await
        .unwrap();
    wait_entry(&engine, bob, "approved", |e| message_from(e, ALICE)).await;
    target.internal_senders.clear();
    engine.set_bots(declared(&[&sender, &target])).await;
    assert!(message_bot(&engine, alice, "bob", "revoked").await.is_err());
    let mut broken = declared(&[&sender]);
    broken.broken.push(target.name);
    engine.set_bots(broken).await;
    assert_eq!(engine.contact_bots(Some("bob")).len(), 0);
    assert!(message_bot(&engine, alice, "bob", "broken").await.is_err());
    assert_eq!(
        inbox(&state_of(&engine, bob).await)
            .iter()
            .filter(|e| message_from(e, ALICE))
            .count(),
        1
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn internal_revocation_survives_a_queued_approval_and_worker_ids() {
    use botd_config::value::ContactMode;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let env = Env::new(root);
    let table = "[access]\ntalk_to=['bob']\nask_before=['message_bot']";
    let (engine, [alice, bob, _]) = team(&env, root, [table, "", ""]).await;
    let task = working_task(&engine, BOB, "bob", 40).await;
    let worker = running_worker(&engine, bob, task).await;
    let sender = member(root, "alice", ALICE, table);
    let mut target = member(root, "bob", BOB, "");
    target.contact = ContactMode::Internal;
    target.internal_senders = vec![ALICE];
    engine.set_bots(declared(&[&sender, &target])).await;
    let sent = support::send_on(&engine, worker, support::command(42), 42, "direct").await;
    assert!(matches!(
        sent,
        botd_store::Outcome::Rejected(botd_domain::Rejection::NotCreated)
    ));
    let held = message_bot(&engine, alice, "bob", "hold me").await.unwrap();
    let decision: DecisionId = id_in(&held, "decision");
    target.internal_senders.clear();
    engine.set_bots(declared(&[&sender, &target])).await;
    answer(&engine, alice, 52, decision, "approve").await;
    let told = wait_entry(
        &engine,
        alice,
        "approval result",
        move |e| matches!(e.source(),InboxSource::Answer{decision:d} if d==decision),
    )
    .await;
    assert!(told.text().contains("could not be done"));
    support::wait_no_pending_effects(&engine).await;
    assert!(
        !inbox(&state_of(&engine, bob).await)
            .iter()
            .any(|e| message_from(e, ALICE))
    );
    engine.shutdown().await;
}
