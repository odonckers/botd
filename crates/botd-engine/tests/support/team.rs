//! Three bots, `alice`, `bob` and `carol`, each with the access table a test
//! gives, for the tests of what bots may do with each other.

#![allow(dead_code, reason = "each test binary uses part of the support")]

use botd_store::testing::origin;
use std::path::Path;
use std::time::{Duration, Instant};

use botd_config::BotDocument;
use botd_config::schema::Access;
use botd_domain::{
    BotId, BotName, DecisionAnswer, DecisionId, InboxEntry, InboxSource, TaskId, TaskPhase,
    ThreadCommand, ThreadId, ThreadStream,
};
use botd_engine::{AgentTool, BotDecl, BotsConfig, Engine, TaskRequest, ToolError};
use serde_json::{Value, json};

use super::standing::{HANGS_THREE_TIMES, bot_state, declared, standing_of, tool};
use super::{Env, PATIENCE, Setup, command, wait_until_on};

pub const ALICE: BotId = BotId::from_u128(0xa1);
pub const BOB: BotId = BotId::from_u128(0xb0);
pub const CAROL: BotId = BotId::from_u128(0xc0);

/// The access table a bot file holds, read as botd reads it.
pub fn access(table: &str) -> Access {
    BotDocument::parse(
        Path::new("x.toml"),
        &format!("instructions = \"x\"\n{table}"),
    )
    .expect("the table is valid")
    .access
}

pub fn member(root: &Path, name: &str, id: BotId, table: &str) -> BotDecl {
    BotDecl {
        access: access(table),
        ..super::bot(root, name, id, None)
    }
}

/// An engine with the bots `alice`, `bob` and `carol`, each with the access
/// table given, the first three turns hanging, and the standing thread of each.
pub async fn team(env: &Env, root: &Path, tables: [&str; 3]) -> (Engine, [ThreadId; 3]) {
    team_with(env, root, tables, |_| {}).await
}

/// A team whose bots config `adjust` has changed: its `max_hops`, or where
/// the bot files an agent writes go.
pub async fn team_with(
    env: &Env,
    root: &Path,
    tables: [&str; 3],
    adjust: impl FnOnce(&mut BotsConfig),
) -> (Engine, [ThreadId; 3]) {
    team_scripted(env, root, tables, HANGS_THREE_TIMES, adjust).await
}

/// [`team_with`] for a team whose agents follow `script` instead of hanging
/// in their first three turns.
pub async fn team_scripted(
    env: &Env,
    root: &Path,
    tables: [&str; 3],
    script: &str,
    adjust: impl FnOnce(&mut BotsConfig),
) -> (Engine, [ThreadId; 3]) {
    let mut setup = Setup::new(script);
    setup.tool_endpoint = Some("http://127.0.0.1:1/mcp".to_owned());
    let (engine, _) = env.start_setup(setup).await;
    let bots = [
        member(root, "alice", ALICE, tables[0]),
        member(root, "bob", BOB, tables[1]),
        member(root, "carol", CAROL, tables[2]),
    ];
    let mut config = declared(&bots.iter().collect::<Vec<_>>());
    adjust(&mut config);
    assert!(engine.set_bots(config).await.is_empty());
    let mut threads = [ThreadId::from_u128(0); 3];
    for (slot, bot) in threads.iter_mut().zip(&bots) {
        *slot = standing_of(&engine, bot.id).await;
    }
    (engine, threads)
}

/// Files a task for `bot` and waits until it works.
pub async fn working_task(engine: &Engine, bot: BotId, name: &str, n: u128) -> TaskId {
    let request = TaskRequest {
        after: Vec::new(),
        bot: BotName::new(name).unwrap(),
        prompt: format!("Work {n}."),
        title: None,
        project: None,
    };
    let task = engine
        .submit_task(command(n), origin(), request)
        .await
        .unwrap()
        .task;
    wait_task(engine, bot, task, |phase| phase == TaskPhase::Working).await;
    task
}

pub async fn wait_task(engine: &Engine, bot: BotId, task: TaskId, ready: fn(TaskPhase) -> bool) {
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
pub async fn wait_entry(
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

pub fn inbox(state: &ThreadStream) -> Vec<InboxEntry> {
    state
        .thread()
        .map(|t| t.inbox().to_vec())
        .unwrap_or_default()
}

/// Whether the entry is a message from the bot `from`.
pub fn message_from(entry: &InboxEntry, from: BotId) -> bool {
    matches!(entry.source(), InboxSource::BotMessage { from: f, .. } if f == from)
}

/// The steps of a kind the log holds, once everything recorded is written.
pub async fn steps(engine: &Engine, env: &Env, kind: &str) -> Vec<String> {
    assert!(engine.flush_steps(PATIENCE).await, "the steps were written");
    env.session()
        .column(&format!("SELECT summary FROM steps WHERE kind = '{kind}'"))
}

pub async fn answer(
    engine: &Engine,
    thread: ThreadId,
    n: u128,
    decision: DecisionId,
    option: &str,
) {
    engine
        .dispatch(
            thread,
            command(n),
            origin(),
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

pub async fn message_bot(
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

pub const ALICE_TALKS_TO_BOB: &str = "[access]\ntalk_to = [\"bob\"]\n";

pub async fn wait_in_flight(engine: &Engine, thread: ThreadId) {
    wait_until_on(engine, thread, "a turn to run", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
}

/// A team whose agents write the bot files they make into a folder of
/// their own, which is answered too.
pub async fn team_making(
    env: &Env,
    root: &Path,
    tables: [&str; 3],
) -> (Engine, [ThreadId; 3], std::path::PathBuf) {
    let config_dir = root.join("made");
    let made = config_dir.join("bots");
    std::fs::create_dir_all(&made).unwrap();
    let (engine, threads) = team_with(env, root, tables, |config| {
        config.config_dir = Some(config_dir);
    })
    .await;
    (engine, threads, made)
}
