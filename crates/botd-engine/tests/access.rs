//! What a bot may reach, through a real store and the fake provider: the
//! tools that message a bot, hand it a task, take a question to a manager and
//! write a bot, the steps `ask_before` holds for the person, and the chain
//! limit. Each is checked against the bot files as they are when the call
//! arrives.

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use botd_config::BotDocument;
use botd_config::schema::Access;
use botd_domain::{
    Attention, BotId, BotName, DecisionAnswer, DecisionId, DecisionKind, InboxEntry, InboxSource,
    TaskId, TaskPhase, ThreadCommand, ThreadId, ThreadStream,
};
use botd_engine::{ActivityViewer, AgentTool, BotDecl, Engine, TaskRequest, ToolError};
use serde_json::{Value, json};
use support::standing::{
    HANGS, bot_state, declared, id_in, open_decisions, refused, running_worker, standing_of, tool,
};
use support::{Env, PATIENCE, Setup, command, state_of, wait_until_on};

#[test]
fn fake_provider() {
    support::fake_provider();
}

const ALICE: BotId = BotId::from_u128(0xa1);
const BOB: BotId = BotId::from_u128(0xb0);
const CAROL: BotId = BotId::from_u128(0xc0);

/// The access table a bot file holds, read as botd reads it.
fn access(table: &str) -> Access {
    BotDocument::parse(
        Path::new("x.toml"),
        &format!("instructions = \"x\"\n{table}"),
    )
    .expect("the table is valid")
    .access
}

fn member(root: &Path, name: &str, id: BotId, table: &str) -> BotDecl {
    BotDecl {
        access: access(table),
        ..support::bot(root, name, id, None)
    }
}

/// An engine with the bots `alice`, `bob` and `carol`, each with the access
/// table given, every turn hanging, and the standing thread of each.
async fn team(env: &Env, root: &Path, tables: [&str; 3]) -> (Engine, [ThreadId; 3]) {
    let mut setup = Setup::new(HANGS);
    setup.tool_endpoint = Some("http://127.0.0.1:1/mcp".to_owned());
    let (engine, _) = env.start_setup(setup).await;
    let bots = [
        member(root, "alice", ALICE, tables[0]),
        member(root, "bob", BOB, tables[1]),
        member(root, "carol", CAROL, tables[2]),
    ];
    assert!(
        engine
            .set_bots(declared(&bots.iter().collect::<Vec<_>>()))
            .await
            .is_empty()
    );
    let mut threads = [ThreadId::from_u128(0); 3];
    for (slot, bot) in threads.iter_mut().zip(&bots) {
        *slot = standing_of(&engine, bot.id).await;
    }
    (engine, threads)
}

/// Files a task for `bot` and waits until it works.
async fn working_task(engine: &Engine, bot: BotId, name: &str, n: u128) -> TaskId {
    let request = TaskRequest {
        bot: BotName::new(name).unwrap(),
        prompt: format!("Work {n}."),
        title: None,
        project: None,
    };
    let task = engine.submit_task(command(n), request).await.unwrap().task;
    wait_task(engine, bot, task, |phase| phase == TaskPhase::Working).await;
    task
}

async fn wait_task(engine: &Engine, bot: BotId, task: TaskId, ready: fn(TaskPhase) -> bool) {
    let until = Instant::now() + PATIENCE;
    loop {
        let phase = bot_state(engine, bot)
            .await
            .bot()
            .and_then(|b| b.task(task))
            .map(botd_domain::Task::phase);
        if phase.is_some_and(ready) {
            return;
        }
        assert!(Instant::now() < until, "timed out waiting for task {task}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits until `thread` holds an inbox entry `wanted` picks.
async fn wait_entry(
    engine: &Engine,
    thread: ThreadId,
    what: &str,
    wanted: impl Fn(&InboxEntry) -> bool + Send + Copy + 'static,
) -> InboxEntry {
    let state = wait_until_on(engine, thread, what, move |s| {
        s.thread().is_some_and(|t| t.inbox().iter().any(wanted))
    })
    .await;
    state
        .thread()
        .unwrap()
        .inbox()
        .iter()
        .find(|e| wanted(e))
        .unwrap()
        .clone()
}

fn inbox(state: &ThreadStream) -> Vec<InboxEntry> {
    state
        .thread()
        .map(|t| t.inbox().to_vec())
        .unwrap_or_default()
}

/// Whether the entry is a message from the bot `from`.
fn message_from(entry: &InboxEntry, from: BotId) -> bool {
    matches!(entry.source(), InboxSource::BotMessage { from: f, .. } if f == from)
}

/// The steps of a kind the log holds, once everything recorded is written.
async fn steps(engine: &Engine, env: &Env, kind: &str) -> Vec<String> {
    assert!(engine.flush_steps(PATIENCE).await, "the steps were written");
    env.session()
        .column(&format!("SELECT summary FROM steps WHERE kind = '{kind}'"))
}

async fn answer(engine: &Engine, thread: ThreadId, n: u128, decision: DecisionId, option: &str) {
    engine
        .dispatch(
            thread,
            command(n),
            ThreadCommand::AnswerDecision {
                decision,
                answer: DecisionAnswer::Choose {
                    option: option.to_owned(),
                },
            },
        )
        .await
        .unwrap();
}

async fn message_bot(
    engine: &Engine,
    from: ThreadId,
    to: &str,
    text: &str,
) -> Result<Value, ToolError> {
    tool(
        engine,
        from,
        AgentTool::MessageBot,
        json!({"bot": to, "text": text}),
    )
    .await
}

const ALICE_TALKS_TO_BOB: &str = "[access]\ntalk_to = [\"bob\"]\n";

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
    assert_eq!(
        entry.source(),
        InboxSource::BotMessage {
            from: ALICE,
            hops: 1
        }
    );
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

    let not_named = message_bot(&engine, alice, "carol", "Hello Carol.").await;
    assert!(refused(&not_named, "talk_to"), "{not_named:?}");
    let nobody = message_bot(&engine, alice, "dave", "Hello?").await;
    assert!(refused(&nobody, "No bot is called"), "{nobody:?}");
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
    assert!(refused(&unasked, "talk_to"), "{unasked:?}");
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
    assert!(refused(&message, "talk_to"), "{message:?}");
    let handed = tool(
        &engine,
        alice,
        AgentTool::HandOffTask,
        json!({"bot": "bob", "brief": "Do a thing."}),
    )
    .await;
    assert!(refused(&handed, "delegate_to"), "{handed:?}");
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
    assert_eq!(may(&from_bob, "alice"), Some(json!(["escalate"])));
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
async fn a_chain_of_steps_stops_at_max_hops_and_tells_the_person_once() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let to_bob = ALICE_TALKS_TO_BOB;
    let to_carol = "[access]\ntalk_to = [\"carol\"]\n";
    let to_alice = "[access]\ntalk_to = [\"alice\"]\n";
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), [to_bob, to_carol, to_alice]).await;
    engine.set_max_hops(2);

    // Step one, taken in no chain, and step two, taken in a turn it started.
    message_bot(&engine, alice, "bob", "One.").await.unwrap();
    wait_in_flight(&engine, bob).await;
    message_bot(&engine, bob, "carol", "Two.").await.unwrap();
    let entry = wait_entry(&engine, carol, "step two", |e| message_from(e, BOB)).await;
    assert_eq!(
        entry.source(),
        InboxSource::BotMessage { from: BOB, hops: 2 }
    );
    wait_in_flight(&engine, carol).await;

    // Step three would pass the limit.
    let third = message_bot(&engine, carol, "alice", "Three.").await;
    assert!(refused(&third, "max_hops"), "{third:?}");
    let open = open_decisions(&engine, carol).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        open[0].kind(),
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

async fn wait_in_flight(engine: &Engine, thread: ThreadId) {
    wait_until_on(engine, thread, "a turn to run", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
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
    assert_eq!(received.hops(), 1);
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
    assert!(refused(&denied, "delegate_to"), "{denied:?}");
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
    assert_eq!(open[0].gate().map(|g| g.tool.as_str()), Some("message_bot"));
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

/// A directory the bot files an agent writes go to.
fn made_dir(engine: &Engine, root: &Path) -> std::path::PathBuf {
    let made = root.join("made");
    std::fs::create_dir_all(&made).unwrap();
    engine.set_bots_dir(made.clone());
    made
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_writes_another_bots_file_and_never_over_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let maker = "[access]\ncreate_bots = \"yes\"\noversee = \"reports\"\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [maker, "", ""]).await;
    let made = made_dir(&engine, dir.path());

    let call = json!({"name": "scout", "instructions": "Scout \"the\" code.\nThen report."});
    let written = tool(&engine, alice, AgentTool::CreateBot, call.clone())
        .await
        .unwrap();
    assert_eq!(written["bot"], "scout");
    let text = std::fs::read_to_string(made.join("scout.toml")).unwrap();
    let parsed = BotDocument::parse(&made.join("scout.toml"), &text).unwrap();
    assert_eq!(parsed.access.reports_to.as_str(), "alice");
    assert_eq!(parsed.access.talk_to, []);
    assert_eq!(parsed.access.delegate_to, []);
    assert!(text.contains("Scout \\\"the\\\" code."), "{text}");

    // The same call again is the same file, and another is refused.
    tool(&engine, alice, AgentTool::CreateBot, call)
        .await
        .unwrap();
    let other = tool(
        &engine,
        alice,
        AgentTool::CreateBot,
        json!({"name": "scout", "instructions": "Something else."}),
    )
    .await;
    assert!(refused(&other, "exists"), "{other:?}");
    assert_eq!(
        std::fs::read_to_string(made.join("scout.toml")).unwrap(),
        text
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_cannot_write_a_bot_that_outranks_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let maker = "[access]\ncreate_bots = \"yes\"\ntalk_to = [\"bob\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [maker, "", ""]).await;
    let made = made_dir(&engine, dir.path());

    let attempts = [
        json!({"name": "a", "instructions": "x", "access": {"oversee": "team"}}),
        json!({"name": "b", "instructions": "x", "access": {"create_bots": "ask"}, }),
        json!({"name": "c", "instructions": "x", "access": {"talk_to": ["carol"]}}),
        json!({"name": "d", "instructions": "x", "access": {"talk_to": ["all"]}}),
        json!({"name": "e", "instructions": "x", "access": {"delegate_to": ["bob"]}}),
        json!({"name": "f", "instructions": "x", "access": {"reports_to": "bob"}}),
        json!({"name": "g", "instructions": "x", "permission_mode": "full_access"}),
    ];
    // `create_bots = "ask"` is narrower than `yes`, so that one is allowed.
    for attempt in attempts {
        let name = attempt["name"].as_str().unwrap().to_owned();
        let result = tool(&engine, alice, AgentTool::CreateBot, attempt).await;
        let written = made.join(format!("{name}.toml")).exists();
        assert_eq!(result.is_ok(), name == "b", "{name}: {result:?}");
        assert_eq!(written, name == "b", "{name}");
    }
    let refusals = steps(&engine, &env, "bot.access_refused").await;
    // Five of the attempts outrank the maker, and the sixth is a mode.
    assert_eq!(refusals.len(), 5, "{refusals:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_bot_holds_every_step_for_approval_that_its_maker_holds() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let maker = "[access]\ncreate_bots = \"yes\"\nask_before = [\"message_bot\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [maker, "", ""]).await;
    let made = made_dir(&engine, dir.path());

    // Leaving the list out, or asking for none, keeps the maker's steps, and
    // asking for more adds to them.
    let calls = [
        json!({"name": "left", "instructions": "x"}),
        json!({"name": "none", "instructions": "x", "access": {"ask_before": []}}),
        json!({"name": "more", "instructions": "x", "access": {"ask_before": ["hand_off_task"]}}),
    ];
    for call in calls {
        let name = call["name"].as_str().unwrap().to_owned();
        tool(&engine, alice, AgentTool::CreateBot, call)
            .await
            .unwrap();
        let path = made.join(format!("{name}.toml"));
        let text = std::fs::read_to_string(&path).unwrap();
        let held: Vec<_> = BotDocument::parse(&path, &text)
            .unwrap()
            .access
            .ask_before
            .iter()
            .map(|step| step.as_str().to_owned())
            .collect();
        let expected: &[&str] = if name == "more" {
            &["message_bot", "hand_off_task"]
        } else {
            &["message_bot"]
        };
        assert_eq!(held, expected, "{name}: {text}");
    }
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_whose_create_bots_asks_shows_the_whole_file_and_writes_it_on_approval() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let maker = "[access]\ncreate_bots = \"ask\"\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [maker, "", ""]).await;
    let made = made_dir(&engine, dir.path());

    let held = tool(
        &engine,
        alice,
        AgentTool::CreateBot,
        json!({"name": "scout", "instructions": "Scout the code."}),
    )
    .await
    .unwrap();
    assert_eq!(held["waiting"], true);
    assert!(!made.join("scout.toml").exists());
    let open = open_decisions(&engine, alice).await;
    assert_eq!(open.len(), 1);
    assert!(
        open[0].question().contains("scout.toml"),
        "{}",
        open[0].question()
    );
    assert!(
        open[0].question().contains("Scout the code."),
        "{}",
        open[0].question()
    );
    assert!(
        open[0].question().contains("reports_to = \"alice\""),
        "{}",
        open[0].question()
    );

    answer(&engine, alice, 53, id_in(&held, "decision"), "approve").await;
    let until = Instant::now() + PATIENCE;
    while !made.join("scout.toml").exists() {
        assert!(Instant::now() < until, "the file was not written");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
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
