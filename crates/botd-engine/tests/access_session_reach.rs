//! A bot that reads, messages and stops plain sessions: what its `sessions`
//! key reaches, what waits for the person, and who the message is from.

mod support;

use botd_domain::ThreadId;
use botd_engine::{AgentTool, Engine, ToolError};
use serde_json::{Value, json};
use support::standing::{id_in, open_decisions, prompts, refused, running_worker, tool};
use support::team::{ALICE, BOB, answer, inbox, message_from, team, wait_entry, working_task};
use support::{state_of, wait_until_on};

#[test]
fn fake_harness() {
    support::fake_harness();
}

fn project(dir: &std::path::Path) -> std::path::PathBuf {
    let project = dir.join("shop");
    std::fs::create_dir_all(&project).unwrap();
    project
}

async fn open(engine: &Engine, bot: ThreadId, shop: &std::path::Path, prompt: &str) -> ThreadId {
    let call = json!({"project": shop.to_string_lossy(), "prompt": prompt});
    let started = tool(engine, bot, AgentTool::StartSession, call)
        .await
        .unwrap();
    id_in(&started, "thread")
}

async fn call(
    engine: &Engine,
    bot: ThreadId,
    which: AgentTool,
    session: ThreadId,
    extra: Value,
) -> Result<Value, ToolError> {
    let mut arguments = json!({"session": session});
    if let (Some(into), Some(from)) = (arguments.as_object_mut(), extra.as_object()) {
        into.extend(from.clone());
    }
    tool(engine, bot, which, arguments).await
}

const START: &str = "[access]\nsessions = \"start\"\n";
const MANAGE: &str = "[access]\nsessions = \"manage\"\n";

#[tokio::test(flavor = "multi_thread")]
async fn start_reaches_the_sessions_a_bot_opened_and_manage_reaches_every_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), [START, MANAGE, ""]).await;

    let mine = open(&engine, alice, &shop, "Look at the cart.").await;
    let bobs = open(&engine, bob, &shop, "Look at the till.").await;

    let read = call(&engine, alice, AgentTool::ReadSession, mine, json!({}))
        .await
        .unwrap();
    assert_eq!(read["session"]["opened_by_you"], true);
    assert_eq!(read["session"]["title"], "Look at the cart.");
    assert!(
        read["messages"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("Look at the cart."),
        "{read}"
    );
    // Another bot's session is refused, naming the key, in the same words
    // as one that does not exist.
    let other = call(&engine, alice, AgentTool::ReadSession, bobs, json!({})).await;
    assert!(refused(&other, "manage"), "{other:?}");
    let nowhere = ThreadId::from_uuid(uuid::Uuid::now_v7());
    let missing = call(&engine, alice, AgentTool::ReadSession, nowhere, json!({})).await;
    assert!(refused(&missing, "manage"), "{missing:?}");
    for which in [AgentTool::MessageSession, AgentTool::StopSession] {
        let result = call(&engine, alice, which, bobs, json!({"text": "hi"})).await;
        assert!(refused(&result, "manage"), "{which:?} {result:?}");
    }

    // A bot that manages reads a session it did not open.
    let theirs = call(&engine, bob, AgentTool::ReadSession, mine, json!({}))
        .await
        .unwrap();
    assert_eq!(theirs["session"]["opened_by_you"], false);
    // A bot with no `sessions` reaches nothing, and the refusal names it.
    let none = call(&engine, carol, AgentTool::ReadSession, mine, json!({})).await;
    assert!(refused(&none, "sessions"), "{none:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_is_not_a_plain_session_is_never_reached() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [MANAGE, MANAGE, ""]).await;
    let task = working_task(&engine, ALICE, "alice", 41).await;
    let worker = running_worker(&engine, alice, task).await;

    for (which, target) in [
        (AgentTool::ReadSession, bob),
        (AgentTool::StopSession, alice),
        (AgentTool::ReadSession, worker),
    ] {
        let result = call(&engine, bob, which, target, json!({})).await;
        assert!(refused(&result, "No plain session"), "{result:?}");
    }
    // A worker runs none of the three.
    let result = call(&engine, worker, AgentTool::ReadSession, bob, json!({})).await;
    assert!(matches!(result, Err(ToolError::Refused(_))), "{result:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_reaches_the_session_framed_as_from_the_bot_and_once() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [START, MANAGE, ""]).await;
    let session = open(&engine, alice, &shop, "Look at the cart.").await;

    let text = json!({"text": "Also check the Firefox build."});
    let sent = call(
        &engine,
        bob,
        AgentTool::MessageSession,
        session,
        text.clone(),
    )
    .await
    .unwrap();
    assert_eq!(sent, json!({"queued": true}));
    let again = call(&engine, bob, AgentTool::MessageSession, session, text).await;
    assert!(again.is_ok());
    let entry = wait_entry(&engine, session, "the message is queued", |e| {
        message_from(e, BOB)
    })
    .await;
    assert!(
        entry.text().starts_with("Message from bot `bob`")
            && entry.text().ends_with("Also check the Firefox build."),
        "{}",
        entry.text()
    );
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 1);

    // The record names the bot as the author, by a tool.
    let db = env.session();
    let origins = db.column(
        "SELECT origin->>'author' || ' ' || (origin->'via'->>'type') \
         || ' ' || (origin->'on_behalf_of')::text \
         FROM events WHERE type = 'inbox_queued' AND payload LIKE '%Message from bot%'",
    );
    assert_eq!(origins, ["bob@test tool [\"owen@test\"]"]);

    let empty = call(
        &engine,
        bob,
        AgentTool::MessageSession,
        session,
        json!({"text": " "}),
    )
    .await;
    assert!(matches!(empty, Err(ToolError::Invalid(_))), "{empty:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_session_has_nothing_running_and_a_stop_with_nothing_to_stop_is_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), [START, "", ""]).await;
    let session = open(&engine, alice, &shop, "Look at the cart.").await;

    let stopped = call(&engine, alice, AgentTool::StopSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(stopped, json!({"stopped": true}));
    support::wait_no_pending_effects(&engine).await;
    let state = state_of(&engine, session).await;
    assert!(state.thread().unwrap().in_flight_turn().is_none());
    let read = call(&engine, alice, AgentTool::ReadSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(read["session"]["state"], "idle");
    let again = call(&engine, alice, AgentTool::StopSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(again, json!({"stopped": false}));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_of_the_three_waits_for_the_person_and_is_done_when_approved() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\n\
                ask_before = [\"read_session\", \"message_session\", \"stop_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;

    let mut gates = Vec::new();
    for (n, (which, extra)) in [
        (AgentTool::ReadSession, json!({})),
        (AgentTool::MessageSession, json!({"text": "Hold on."})),
        (AgentTool::StopSession, json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        let waiting = call(&engine, alice, which, session, extra).await.unwrap();
        assert_eq!(waiting["waiting"], true, "{waiting}");
        gates.push((n, id_in(&waiting, "decision")));
    }
    let open = open_decisions(&engine, alice).await;
    let names: Vec<_> = open
        .iter()
        .filter_map(|d| d.kind().gate().map(|g| g.tool.name()))
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(open.iter().any(|d| d.question().contains("Hold on.")));
    // Nothing was said into the session while the steps waited.
    assert_eq!(prompts(&state_of(&engine, session).await).len(), 1);

    for (n, decision) in gates {
        answer(&engine, alice, 80 + n as u128, decision, "approve").await;
    }
    support::wait_no_pending_effects(&engine).await;
    let state = wait_until_on(&engine, alice, "the thread read each answer", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .filter(|e| e.text().contains("Approved"))
                .count()
                >= 3
        })
    })
    .await;
    let said: Vec<String> = inbox(&state).iter().map(|e| e.text().to_owned()).collect();
    assert!(
        said.iter().any(|p| p.contains("Look at the till.")),
        "the read's answer reached the thread: {said:?}"
    );
    let theirs = inbox(&state_of(&engine, session).await);
    assert!(
        theirs.iter().any(|e| e.text().ends_with("Hold on.")),
        "{theirs:?}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_message_is_refused_when_the_session_was_archived_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\nask_before = [\"message_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;
    let waiting = call(
        &engine,
        alice,
        AgentTool::MessageSession,
        session,
        json!({"text": "Hold on."}),
    )
    .await
    .unwrap();
    let decision = id_in(&waiting, "decision");

    engine
        .dispatch(
            session,
            botd_domain::CommandId::from_uuid(uuid::Uuid::from_u128(0x5eed)),
            botd_store::testing::origin(),
            botd_domain::ThreadCommand::SetArchived { archived: true },
        )
        .await
        .unwrap();
    answer(&engine, alice, 90, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let entry = wait_entry(&engine, alice, "the refusal is read", |e| {
        e.text().contains("could not be done")
    })
    .await;
    assert!(entry.text().contains("archived"), "{}", entry.text());
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 0);
    engine.shutdown().await;
}
