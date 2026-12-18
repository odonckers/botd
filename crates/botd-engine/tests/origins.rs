//! Who each event names as its author, through a real store and the fake
//! provider: a person typing, a bot messaging another bot, a task a person
//! files, and a tool call that claims another author.

mod support;

use botd_engine::AgentTool;
use botd_store::testing::origin;
use serde_json::{Value, json};
use support::standing::tool;
use support::team::{
    ALICE, ALICE_TALKS_TO_BOB, message_bot, message_from, team, wait_entry, working_task,
};
use support::{Env, create_thread, send};

#[test]
fn fake_provider() {
    support::fake_provider();
}

/// The origins of the events whose type is `kind`, in the order committed.
fn origins(env: &Env, stream_like: &str, kind: &str) -> Vec<Value> {
    env.session()
        .column(&format!(
            "SELECT coalesce(origin::text, 'null') FROM events
             WHERE stream LIKE '{stream_like}' AND type = '{kind}' ORDER BY sequence"
        ))
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_a_person_types_names_the_person_on_their_device() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start("started\ncomplete\n").await;
    create_thread(&engine).await;
    send(&engine, 0, "Hello.").await;

    let want = serde_json::to_value(origin()).unwrap();
    let queued = origins(&env, "thread:%", "turn_queued");
    assert_eq!(queued, std::slice::from_ref(&want));
    assert_eq!(want["via"], json!({"type": "device", "device": "local"}));
    // The thread's creation is the person's too.
    assert_eq!(origins(&env, "thread:%", "thread_created"), [want]);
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

    let sent = env.session().column(
        "SELECT origin::text FROM events
         WHERE type = 'inbox_queued' AND origin->'via'->>'type' = 'tool'",
    );
    assert!(
        !sent.is_empty(),
        "the message was queued under a tool origin"
    );
    for text in sent {
        let origin: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(origin["author"], "alice@test", "{origin}");
        assert_eq!(origin["on_behalf_of"], json!(["owen@test"]), "{origin}");
    }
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

    let authors = env.session().column(
        "SELECT DISTINCT origin->>'author' FROM events
         WHERE type = 'inbox_queued' AND origin->'via'->>'type' = 'tool'",
    );
    assert_eq!(authors, ["alice@test"]);
    let forged = env
        .session()
        .scalar("SELECT count(*) FROM events WHERE origin::text LIKE '%mallory%'");
    assert_eq!(forged, "0");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_a_person_files_is_theirs_and_its_work_acts_for_them() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, [..]) = team(&env, dir.path(), ["", "", ""]).await;
    working_task(&engine, ALICE, "alice", 1).await;

    let owen = "owen@test";
    let at = |kind: &str| -> Value { origins(&env, "%", kind).remove(0) };
    // The person filed it, and the bot's inbox took it as theirs.
    assert_eq!(at("task_submitted")["author"], owen);
    assert_eq!(at("task_submitted")["via"]["type"], "device");
    assert_eq!(at("inbox_queued")["author"], owen);
    // The daemon starts the work for the person, and the agent's own
    // output is the bot's, acting for the person.
    let start = at("turn_queued");
    assert_eq!(start["author"], "botd@test");
    assert_eq!(start["via"]["type"], "daemon");
    assert_eq!(start["on_behalf_of"], json!([owen]));
    let running = at("turn_running");
    assert_eq!(running["author"], "alice@test");
    assert_eq!(running["via"]["type"], "provider");
    assert_eq!(running["on_behalf_of"], json!([owen]));
    // Housekeeping is the daemon's and acts for no one.
    let created = origins(&env, "thread:%", "thread_created");
    assert!(
        created.iter().all(|o| o["on_behalf_of"] == json!([])),
        "{created:?}"
    );
    engine.shutdown().await;
}
