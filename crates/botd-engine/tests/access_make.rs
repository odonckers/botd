//! A bot that writes another bot's file: what it may write, what it never
//! overwrites, and what waits for the person first.

mod support;

use std::time::{Duration, Instant};

use botd_config::BotDocument;
use botd_engine::AgentTool;
use serde_json::json;
use support::standing::{id_in, open_decisions, refused, tool};
use support::team::{answer, steps, team_making};
use support::{Env, PATIENCE};

#[test]
fn fake_provider() {
    support::fake_provider();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_writes_another_bots_file_and_never_over_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let maker = "[access]\ncreate_bots = \"yes\"\noversee = \"reports\"\n";
    let (engine, [alice, ..], made) = team_making(&env, dir.path(), [maker, "", ""]).await;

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
    assert_eq!(
        parsed.file.instructions,
        "Scout \"the\" code.\nThen report."
    );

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
    let (engine, [alice, ..], made) = team_making(&env, dir.path(), [maker, "", ""]).await;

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
    let (engine, [alice, ..], made) = team_making(&env, dir.path(), [maker, "", ""]).await;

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
    let (engine, [alice, ..], made) = team_making(&env, dir.path(), [maker, "", ""]).await;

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
