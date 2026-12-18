//! A bot named `chief` with a standing thread, and the calls of its agent
//! tools, for the tests of what a person hands it and what it asks back.

#![allow(dead_code, reason = "each test binary uses part of the support")]

use std::path::Path;

use botd_domain::{
    BotId, BotName, BotStream, Decision, DecisionId, ItemContent, TaskId, TaskPhase, ThreadId,
    ThreadStream,
};
use botd_engine::{AgentTool, BotDecl, Bots, Engine, TaskRequest, ToolError};
use serde_json::{Value, json};

use super::{Env, PATIENCE, Setup, command, wait_until_on};

/// Every fake turn says something and completes.
pub const SAYS: &str = "
started
say Done.
complete
---
started
say Thanks.
complete
";

/// Every fake turn starts and waits to be interrupted.
pub const HANGS: &str = "
started
hang
";

pub fn chief(root: &Path) -> BotDecl {
    super::bot(
        root,
        "chief",
        BotId::from_u128(0xc1),
        Some("# chief\nPlain and short."),
    )
}

pub fn declared(bots: &[&BotDecl]) -> Bots {
    Bots {
        declared: bots.iter().map(|b| (*b).clone()).collect(),
        broken: Vec::new(),
    }
}

pub fn request(prompt: &str) -> TaskRequest {
    TaskRequest {
        bot: BotName::new("chief").unwrap(),
        prompt: prompt.to_owned(),
        title: None,
        project: None,
    }
}

/// An engine with the bot `chief` set up, and the bot's standing thread.
pub async fn started(env: &Env, script: &str, root: &Path) -> (Engine, BotDecl, ThreadId) {
    let mut setup = Setup::new(script);
    setup.tool_endpoint = Some("http://127.0.0.1:1/mcp".to_owned());
    let (engine, _) = env.start_setup(setup).await;
    let bot = chief(root);
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await;
    (engine, bot, thread)
}

pub async fn bot_state(engine: &Engine, bot: BotId) -> BotStream {
    engine.read(move |r| r.load(bot)).await.unwrap()
}

pub async fn standing_of(engine: &Engine, bot: BotId) -> ThreadId {
    bot_state(engine, bot)
        .await
        .bot()
        .and_then(|b| b.standing())
        .map(|s| s.thread)
        .expect("a standing thread")
}

/// Files a task under command `n` and waits until the bot has taken it up.
pub async fn working_task(engine: &Engine, bot: BotId, n: u128, prompt: &str) -> TaskId {
    let task = engine
        .submit_task(command(n), request(prompt))
        .await
        .unwrap()
        .task;
    let until = std::time::Instant::now() + PATIENCE;
    loop {
        let phase = bot_state(engine, bot)
            .await
            .bot()
            .and_then(|b| b.task(task))
            .map(botd_domain::Task::phase);
        if phase == Some(TaskPhase::Working) {
            return task;
        }
        assert!(
            std::time::Instant::now() < until,
            "timed out waiting for the task to be taken"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Calls a tool as `caller`.
pub async fn tool(
    engine: &Engine,
    caller: ThreadId,
    tool: AgentTool,
    arguments: Value,
) -> Result<Value, ToolError> {
    engine.call_tool(caller, tool, Some(arguments)).await
}

/// The id a tool's answer holds under `key`.
pub fn id_in<T: std::str::FromStr>(answer: &Value, key: &str) -> T {
    answer[key]
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or_else(|| panic!("an id under `{key}` in {answer}"))
}

pub fn refused(result: &Result<impl std::fmt::Debug, ToolError>, saying: &str) -> bool {
    matches!(result, Err(ToolError::Refused(why)) if why.contains(saying))
}

/// Starts a worker for `task` as `caller` and waits until its turn runs.
pub async fn running_worker(engine: &Engine, caller: ThreadId, task: TaskId) -> ThreadId {
    let answer = tool(
        engine,
        caller,
        AgentTool::StartWorker,
        json!({"prompt": "Wait.", "task": task}),
    )
    .await
    .unwrap();
    let worker: ThreadId = id_in(&answer, "thread");
    wait_until_on(engine, worker, "the worker's turn to run", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
    worker
}

/// The text of every user message the thread was given, in order.
pub fn prompts(state: &ThreadStream) -> Vec<String> {
    state
        .thread()
        .unwrap()
        .items()
        .iter()
        .filter_map(|i| match i.content() {
            ItemContent::UserMessage(m) => Some(m.text.clone()),
            ItemContent::Provider(_) => None,
        })
        .collect()
}

/// The decisions of `thread` that wait on the person.
pub async fn open_decisions(engine: &Engine, thread: ThreadId) -> Vec<Decision> {
    super::state_of(engine, thread)
        .await
        .thread()
        .map(|t| t.open_decisions().cloned().collect())
        .unwrap_or_default()
}

/// Raises a decision as `caller`, and answers its id.
pub async fn raise(
    engine: &Engine,
    caller: ThreadId,
    arguments: Value,
) -> Result<DecisionId, ToolError> {
    let answer = tool(engine, caller, AgentTool::RaiseDecision, arguments).await?;
    Ok(id_in(&answer, "decision"))
}
