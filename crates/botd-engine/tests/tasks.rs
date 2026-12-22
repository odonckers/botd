//! Tasks, worker threads and the thread inbox, through a real store and the
//! fake harness: a task a client files is read by the bot's standing
//! thread, the bot starts workers and hears what they say, and ending a task
//! stops its workers.

mod support;

use botd_store::testing::origin;
use std::path::Path;

use botd_domain::{
    BotCommand, BotId, BotStream, Hops, InboxSource, InboxState, ItemContent, PermissionMode,
    ProjectSelector, Rejection, StreamId, Task, TaskId, TaskPhase, ThreadId, ThreadRole,
    TurnOutcome,
};
use botd_engine::{
    AgentTool, BotDecl, BotsConfig, Engine, Handed, Outcome, SubmitError, TaskRequest, ToolError,
};
use serde_json::{Value, json};
use support::{Env, PATIENCE, Setup, command, state_of, wait_no_pending_effects, wait_until_on};

#[test]
fn fake_harness() {
    support::fake_harness();
}

/// Every fake turn says something and completes.
const SAYS: &str = "
started
say Done.
complete
---
started
say Thanks.
complete
";

/// Every fake turn starts and waits to be interrupted.
const HANGS: &str = "
started
hang
";

fn chief(root: &Path) -> BotDecl {
    support::bot(
        root,
        "chief",
        BotId::from_u128(0xc1),
        Some("# chief\nPlain and short."),
    )
}

fn declared(bots: &[&BotDecl]) -> BotsConfig {
    BotsConfig {
        declared: bots.iter().map(|b| (*b).clone()).collect(),
        max_hops: Hops::new(6),
        ..BotsConfig::default()
    }
}

fn request(prompt: &str) -> TaskRequest {
    TaskRequest {
        after: Vec::new(),
        bot: botd_domain::BotName::new("chief").unwrap(),
        prompt: prompt.to_owned(),
        title: None,
        project: None,
    }
}

/// An engine with the bot `chief` set up, and the bot's standing thread.
async fn started(env: &Env, script: &str, root: &Path) -> (Engine, BotDecl, ThreadId) {
    let mut setup = Setup::new(script);
    setup.tool_endpoint = Some("http://127.0.0.1:1/mcp".to_owned());
    let (engine, _) = env.start_setup(setup).await;
    let bot = chief(root);
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let thread = standing_of(&engine, bot.id).await;
    (engine, bot, thread)
}

async fn bot_state(engine: &Engine, bot: BotId) -> BotStream {
    engine.read(move |r| r.load(bot)).await.unwrap()
}

async fn standing_of(engine: &Engine, bot: BotId) -> ThreadId {
    bot_state(engine, bot)
        .await
        .bot()
        .and_then(|b| b.standing())
        .map(|s| s.thread)
        .expect("a standing thread")
}

async fn task_of(engine: &Engine, bot: BotId, task: TaskId) -> Task {
    bot_state(engine, bot)
        .await
        .bot()
        .and_then(|b| b.task(task))
        .cloned()
        .expect("the task")
}

async fn wait_task(
    engine: &Engine,
    bot: BotId,
    task: TaskId,
    what: &str,
    ready: impl Fn(&Task) -> bool,
) -> Task {
    let until = std::time::Instant::now() + PATIENCE;
    loop {
        let found = task_of(engine, bot, task).await;
        if ready(&found) {
            return found;
        }
        assert!(
            std::time::Instant::now() < until,
            "timed out waiting for {what}: {found:#?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The text of every user message the thread was given, in order.
fn prompts(state: &botd_domain::ThreadStream) -> Vec<String> {
    state
        .thread()
        .unwrap()
        .items()
        .iter()
        .filter_map(|i| match i.content() {
            ItemContent::UserMessage(m) => Some(m.text.clone()),
            ItemContent::Harness(_) => None,
        })
        .collect()
}

/// What the fake logged of the endpoint it was given: the thread, its URL
/// and its token, for each session opened.
fn tool_lines(env: &Env) -> Vec<(ThreadId, String, String)> {
    env.log_lines()
        .iter()
        .filter_map(|l| l.strip_prefix("sent tools "))
        .map(|l| {
            let mut parts = l.split(' ');
            let thread = parts.next().unwrap().parse().unwrap();
            (
                thread,
                parts.next().unwrap().to_owned(),
                parts.next().unwrap().to_owned(),
            )
        })
        .collect()
}

/// Files a task under command `n` and waits until the bot has taken it up.
async fn working_task(engine: &Engine, bot: BotId, n: u128, prompt: &str) -> TaskId {
    let task = engine
        .submit_task(command(n), origin(), request(prompt))
        .await
        .unwrap()
        .task;
    wait_task(engine, bot, task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    task
}

/// What `start_worker` is asked: a prompt, and perhaps the task.
fn call(prompt: &str, task: Option<TaskId>) -> Value {
    json!({"prompt": prompt, "task": task})
}

/// Calls a tool as `caller`.
async fn tool(
    engine: &Engine,
    caller: ThreadId,
    tool: AgentTool,
    arguments: Value,
) -> Result<Value, ToolError> {
    support::standing::in_turn(engine, caller).await;
    engine.call_tool(caller, tool, Some(arguments)).await
}

/// The id a tool's answer holds under `key`.
fn id_in<T: std::str::FromStr>(answer: &Value, key: &str) -> T {
    answer[key]
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or_else(|| panic!("an id under `{key}` in {answer}"))
}

/// Starts a worker as `caller`, and answers its thread and its task.
async fn start_worker(
    engine: &Engine,
    caller: ThreadId,
    arguments: Value,
) -> Result<(ThreadId, TaskId), ToolError> {
    let answer = tool(engine, caller, AgentTool::StartWorker, arguments).await?;
    Ok((id_in(&answer, "thread"), id_in(&answer, "task")))
}

/// Sends a message as `caller`.
async fn message(
    engine: &Engine,
    caller: ThreadId,
    thread: ThreadId,
    text: &str,
) -> Result<Value, ToolError> {
    let arguments = json!({"thread": thread, "text": text});
    tool(engine, caller, AgentTool::MessageThread, arguments).await
}

/// Reports on a task as `caller`, and answers the phase it is in.
async fn report(
    engine: &Engine,
    caller: ThreadId,
    task: TaskId,
    kind: &str,
    text: &str,
) -> Result<Value, ToolError> {
    let arguments = json!({"task": task, "report": kind, "text": text});
    tool(engine, caller, AgentTool::ReportTask, arguments).await
}

/// Starts a worker for `task` as `caller` and waits until its turn runs.
async fn running_worker(engine: &Engine, caller: ThreadId, task: TaskId) -> ThreadId {
    let (worker, _) = start_worker(engine, caller, call("Wait.", Some(task)))
        .await
        .unwrap();
    wait_until_on(engine, worker, "the worker's turn to run", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
    worker
}

fn refused(result: &Result<impl std::fmt::Debug, ToolError>, saying: &str) -> bool {
    matches!(result, Err(ToolError::Refused(why)) if why.contains(saying))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_read_by_the_standing_thread_and_marked_working() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;

    let submitted = engine
        .submit_task(
            command(1),
            origin(),
            request("Add a --json flag.\n\nTo bot bots."),
        )
        .await
        .unwrap();
    assert_eq!(submitted.bot, bot.id);

    let task = wait_task(
        &engine,
        bot.id,
        submitted.task,
        "the task to be taken",
        |t| t.phase() == TaskPhase::Working,
    )
    .await;
    assert_eq!(task.title(), "Add a --json flag.");
    assert!(task.brief().contains("To bot bots."));
    assert!(task.project().is_none());

    // The task reached the thread through its inbox, as one turn that
    // carried it.
    let state = wait_until_on(&engine, standing, "the task's turn to settle", |s| {
        s.thread().is_some_and(|t| {
            t.turns().iter().all(|turn| turn.phase().is_settled()) && !t.turns().is_empty()
        })
    })
    .await;
    let thread = state.thread().unwrap();
    assert_eq!(thread.inbox().len(), 1);
    let entry = &thread.inbox()[0];
    assert_eq!(
        entry.source(),
        InboxSource::Task {
            task: submitted.task
        }
    );
    assert_eq!(thread.inbox_state(entry), InboxState::Delivered);
    let texts = prompts(&state);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains(&submitted.task.to_string()), "{texts:?}");
    assert!(texts[0].contains("To bot bots."), "{texts:?}");
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn filing_the_same_command_again_files_one_task() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;

    let first = engine
        .submit_task(command(1), origin(), request("Do the thing."))
        .await
        .unwrap();
    let again = engine
        .submit_task(command(1), origin(), request("Do the thing."))
        .await
        .unwrap();
    assert_eq!(first, again);
    wait_task(&engine, bot.id, first.task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    assert_eq!(
        bot_state(&engine, bot.id)
            .await
            .bot()
            .unwrap()
            .tasks()
            .len(),
        1
    );
    let state = state_of(&engine, standing).await;
    assert_eq!(state.thread().unwrap().inbox().len(), 1);

    // Another command is another task.
    let other = engine
        .submit_task(command(2), origin(), request("Do the thing."))
        .await
        .unwrap();
    assert_ne!(other.task, first.task);
    // A version 5 id is the engine's.
    let reserved =
        botd_domain::CommandId::from_uuid(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, b"x"));
    assert!(matches!(
        engine.submit_task(reserved, origin(), request("x")).await,
        Err(SubmitError::Engine(
            botd_engine::EngineError::ReservedCommandId(_)
        ))
    ));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_filed_as_the_server_stops_is_read_once_after_it_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;
    let submitted = engine
        .submit_task(command(1), origin(), request("Survive a restart."))
        .await
        .unwrap();
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    let mut setup = Setup::new(SAYS);
    setup.bots = declared(&[&bot]);
    let (engine, _) = env.start_setup(setup).await;
    wait_task(
        &engine,
        bot.id,
        submitted.task,
        "the task to be taken",
        |t| t.phase() == TaskPhase::Working,
    )
    .await;
    wait_no_pending_effects(&engine).await;
    let state = wait_until_on(&engine, standing, "the turn to settle", |s| {
        s.thread().is_some_and(|t| {
            !t.turns().is_empty() && t.turns().iter().all(|turn| turn.phase().is_settled())
        })
    })
    .await;
    // However far it got before the stop, the thread read the task once: a
    // turn the stop cut short before the harness took its prompt is tried
    // again, and one that was read is not.
    let thread = state.thread().unwrap();
    assert_eq!(thread.inbox().len(), 1);
    assert_eq!(
        thread.inbox_state(&thread.inbox()[0]),
        InboxState::Delivered
    );
    let read = thread
        .turns()
        .iter()
        .filter(|t| t.outcome() == Some(&TurnOutcome::Completed))
        .count();
    assert_eq!(read, 1, "{:?}", thread.turns());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_runs_with_no_soul_and_its_result_reaches_the_bot() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS_THEN_HANGS, dir.path()).await;
    let submitted = engine
        .submit_task(command(1), origin(), request("Build it."))
        .await
        .unwrap();
    wait_task(
        &engine,
        bot.id,
        submitted.task,
        "the task to be taken",
        |t| t.phase() == TaskPhase::Working,
    )
    .await;
    // The bot has read the task and ended its turn. It starts the worker in
    // the next, which waits.
    wait_until_on(&engine, standing, "the task's turn to settle", |s| {
        s.thread().is_some_and(|t| {
            !t.turns().is_empty() && t.turns().iter().all(|turn| turn.phase().is_settled())
        })
    })
    .await;

    let (worker, served) = start_worker(
        &engine,
        standing,
        call("Write the parser.", Some(submitted.task)),
    )
    .await
    .unwrap();
    assert_eq!(served, submitted.task);

    let state = wait_until_on(&engine, worker, "the worker's turn to settle", |s| {
        s.thread().is_some_and(|t| {
            !t.turns().is_empty() && t.turns().iter().all(|turn| turn.phase().is_settled())
        })
    })
    .await;
    let found = state.thread().unwrap();
    assert_eq!(
        found.role(),
        ThreadRole::Worker {
            bot: bot.id,
            task: submitted.task,
            parent: standing
        }
    );
    assert_eq!(found.title(), "Write the parser.");
    // Its prompt is the assignment and nothing of the bot's soul or memory.
    assert_eq!(prompts(&state), ["Write the parser."]);
    assert_eq!(
        found.model(),
        state_of(&engine, standing).await.thread().unwrap().model()
    );

    // The bot's thread is told what the worker said, as a turn of its own,
    // once the one it is in ends.
    support::standing::end_turn(&engine, standing).await;
    let after = wait_until_on(&engine, standing, "the result to be read", |s| {
        let t = s.thread().unwrap();
        t.turns().len() == 3 && t.turns().iter().all(|turn| turn.phase().is_settled())
    })
    .await;
    let inbox = after.thread().unwrap().inbox();
    assert_eq!(inbox.len(), 2);
    assert_eq!(
        inbox[1].source(),
        InboxSource::WorkerResult {
            task: submitted.task,
            thread: worker
        }
    );
    assert!(inbox[1].text().contains("Done."), "{}", inbox[1].text());
    assert!(
        inbox[1].text().contains(&worker.to_string()),
        "{}",
        inbox[1].text()
    );
    wait_no_pending_effects(&engine).await;
    // Told once.
    assert_eq!(prompts(&after).len(), 3);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_task_stops_its_workers_and_nobody_hears_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Never finish.").await;
    let worker = running_worker(&engine, standing, task).await;

    let cancel = BotCommand::CancelTask { task };
    let outcome = engine
        .bot_command(bot.id, command(2), origin(), cancel)
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    assert_eq!(
        task_of(&engine, bot.id, task).await.phase(),
        TaskPhase::Cancelled
    );
    let state = wait_until_on(&engine, worker, "the worker's turn to end", |s| {
        s.thread()
            .is_some_and(|t| t.turns().iter().all(|turn| turn.phase().is_settled()))
    })
    .await;
    assert_eq!(
        state.thread().unwrap().turns()[0].outcome(),
        Some(&TurnOutcome::Interrupted)
    );
    wait_no_pending_effects(&engine).await;
    // The standing thread heard nothing of the worker: its task is over.
    let standing_state = state_of(&engine, standing).await;
    assert!(
        standing_state
            .thread()
            .unwrap()
            .inbox()
            .iter()
            .all(|e| !matches!(e.source(), InboxSource::WorkerResult { .. }))
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_task_takes_no_more_workers_and_cancels_to_no_effect() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Cancel me.").await;
    let cancel = || BotCommand::CancelTask { task };
    engine
        .bot_command(bot.id, command(2), origin(), cancel())
        .await
        .unwrap();

    let more = start_worker(&engine, standing, call("More.", Some(task))).await;
    assert!(refused(&more, "cancelled"), "{more:?}");
    // Cancelling it again records nothing.
    let again = engine
        .bot_command(bot.id, command(3), origin(), cancel())
        .await
        .unwrap();
    assert!(
        matches!(&again, Outcome::Accepted { events } if events.start == events.end),
        "{again:?}"
    );
    // A task nobody knows is refused.
    let unknown = BotCommand::CancelTask {
        task: TaskId::from_u128(0x99),
    };
    let unknown = engine
        .bot_command(bot.id, command(4), origin(), unknown)
        .await
        .unwrap();
    assert!(
        matches!(unknown, Outcome::Rejected(Rejection::NoSuchTask { .. })),
        "{unknown:?}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_is_started_for_a_named_open_task_within_its_parents_mode() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Split me.").await;

    // A standing thread names the task, and one that is its bot's.
    let unnamed = start_worker(&engine, standing, call("Go.", None)).await;
    assert!(refused(&unnamed, &task.to_string()), "{unnamed:?}");
    let strange = TaskId::from_u128(0x99);
    let strange = start_worker(&engine, standing, call("Go.", Some(strange))).await;
    assert!(refused(&strange, "not one of this bot's"), "{strange:?}");
    let empty = start_worker(&engine, standing, call("  ", Some(task))).await;
    assert!(matches!(empty, Err(ToolError::Refused(_))));
    // Nor may a worker run in a mode wider than its parent's.
    let wide = json!({"prompt": "Go.", "task": task, "permission_mode": "full_access"});
    let wide = start_worker(&engine, standing, wide).await;
    assert!(refused(&wide, "wider"), "{wide:?}");

    let narrow = json!({"prompt": "Go.", "task": task, "permission_mode": "approval_required"});
    let (worker, _) = start_worker(&engine, standing, narrow).await.unwrap();
    let found = wait_until_on(&engine, worker, "the worker to exist", |s| {
        s.thread().is_some()
    })
    .await;
    assert_eq!(
        found.thread().unwrap().permission_mode(),
        PermissionMode::ApprovalRequired
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_serves_its_own_task_and_leaves_reporting_to_the_bot() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Split me.").await;
    let worker = running_worker(&engine, standing, task).await;

    let other = TaskId::from_u128(0x99);
    let other = start_worker(&engine, worker, call("Go.", Some(other))).await;
    assert!(refused(&other, "serves task"), "{other:?}");
    // It may start a sibling for its own task, naming it or not.
    let (_, served) = start_worker(&engine, worker, call("Help.", None))
        .await
        .unwrap();
    assert_eq!(served, task);
    let subtask = json!({"parent": task, "title": "Part", "brief": "A part."});
    let subtask = tool(&engine, worker, AgentTool::CreateSubtask, subtask).await;
    assert!(
        refused(&subtask, "Only the bot's own thread"),
        "{subtask:?}"
    );
    let status = report(&engine, worker, task, "status", "x").await;
    assert!(refused(&status, "Only the bot's own thread"), "{status:?}");

    // A thread that belongs to no bot has no tools.
    support::create_thread(&engine).await;
    let session = start_worker(&engine, support::THREAD, call("Go.", None)).await;
    assert!(refused(&session, "no bot"), "{session:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_go_between_the_threads_of_one_bot_only() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Talk.").await;
    let worker = running_worker(&engine, standing, task).await;
    support::create_thread(&engine).await;

    message(&engine, worker, standing, "Which flag?")
        .await
        .unwrap();
    message(&engine, standing, worker, "The long one.")
        .await
        .unwrap();
    let to_self = message(&engine, standing, standing, "Hi.").await;
    assert!(refused(&to_self, "itself"), "{to_self:?}");
    let to_session = message(&engine, standing, support::THREAD, "Hi.").await;
    assert!(matches!(to_session, Err(ToolError::Refused(_))));
    let blank = message(&engine, standing, worker, " ").await;
    assert!(matches!(blank, Err(ToolError::Refused(_))));

    // Each reads who sent it, so that no one is taken for the person.
    let from = |sender: ThreadId, text: String| {
        move |s: &botd_domain::ThreadStream| -> bool {
            s.thread().is_some_and(|t| {
                t.inbox().iter().any(|e| {
                    matches!(e.source(), InboxSource::Message { from, .. } if from == sender)
                        && e.text() == text
                })
            })
        }
    };
    wait_until_on(
        &engine,
        standing,
        "the worker's message",
        from(
            worker,
            format!("Message from worker thread {worker} (task {task}):\n\nWhich flag?"),
        ),
    )
    .await;
    wait_until_on(
        &engine,
        worker,
        "the bot's message",
        from(
            standing,
            format!("Message from the bot's standing thread {standing}:\n\nThe long one."),
        ),
    )
    .await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_reports_splits_and_ends_a_task_through_its_tools() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = engine
        .submit_task(command(1), origin(), request("The whole."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;

    let phase = report(&engine, standing, task, "status", "Reading the code.")
        .await
        .unwrap();
    assert_eq!(phase["phase"], "working");
    let found = task_of(&engine, bot.id, task).await;
    assert_eq!(found.doing(), Some("Reading the code."));

    let subtask = json!({"parent": task, "title": "A part", "brief": "Just a part."});
    let part = tool(&engine, standing, AgentTool::CreateSubtask, subtask)
        .await
        .unwrap();
    let part: TaskId = id_in(&part, "task");
    assert_eq!(
        task_of(&engine, bot.id, part).await.phase(),
        TaskPhase::Working
    );
    assert_eq!(task_of(&engine, bot.id, part).await.parent(), Some(task));

    // The whole is done only when its parts are, and the refusal says which.
    let early = report(&engine, standing, task, "done", "All of it.").await;
    assert!(
        matches!(&early, Err(ToolError::Refused(w)) if w.contains(&part.to_string())),
        "{early:?}"
    );
    report(&engine, standing, part, "done", "The part.")
        .await
        .unwrap();
    let phase = report(&engine, standing, task, "done", "All of it.")
        .await
        .unwrap();
    assert_eq!(phase["phase"], "done");
    let ended = task_of(&engine, bot.id, task).await;
    assert_eq!(
        ended.outcome(),
        Some(&botd_domain::TaskOutcome::Done {
            summary: "All of it.".to_owned()
        })
    );
    assert_eq!(ended.doing(), None);
    let late = report(&engine, standing, task, "status", "More.").await;
    assert!(
        matches!(&late, Err(ToolError::Refused(w)) if w.contains("done")),
        "{late:?}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_thread_gets_a_token_that_lasts_as_long_as_its_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    // A plain session gets no endpoint.
    support::create_thread(&engine).await;
    support::send(&engine, 1, "hello").await;
    support::wait_phase(&engine, support::turn(1), botd_domain::TurnPhase::Running).await;
    assert!(tool_lines(&env).is_empty(), "{:?}", tool_lines(&env));

    let task = engine
        .submit_task(command(1), origin(), request("Take a token."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    let (worker, _) = start_worker(&engine, standing, call("Wait.", Some(task)))
        .await
        .unwrap();
    // A turn is in flight from the moment it starts, before its session is
    // opened and given the endpoint; it runs once the harness confirms it.
    for thread in [standing, worker] {
        wait_until_on(&engine, thread, "the turn to run", |s| {
            s.thread()
                .and_then(|t| t.in_flight_turn())
                .is_some_and(|t| t.phase() == botd_domain::TurnPhase::Running)
        })
        .await;
    }

    let lines = tool_lines(&env);
    assert_eq!(lines.len(), 2, "{lines:?}");
    for (thread, url, token) in &lines {
        assert_eq!(url, "http://127.0.0.1:1/mcp");
        assert_eq!(engine.tool_thread(token), Some(*thread));
    }
    let threads: Vec<_> = lines.iter().map(|l| l.0).collect();
    assert!(threads.contains(&standing) && threads.contains(&worker));
    assert_ne!(lines[0].2, lines[1].2);
    assert_eq!(engine.tool_thread("nonsense"), None);

    // The token is not in the log, which anyone may read.
    for (_, _, token) in &lines {
        let events = engine
            .read(move |r| {
                r.stream_events(StreamId::Bot(bot.id), botd_domain::StreamVersion(0), 1000)
            })
            .await
            .unwrap();
        for event in events {
            assert!(!format!("{event:?}").contains(token.as_str()));
        }
    }

    engine.shutdown().await;
    for (_, _, token) in &lines {
        assert_eq!(
            engine.tool_thread(token),
            None,
            "void once the session closed"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_names_its_project_by_title_or_path() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, _) = started(&env, SAYS, dir.path()).await;
    let work = dir.path().join("work-here");
    std::fs::create_dir_all(&work).unwrap();

    // A path that is a folder opens a project for it, once.
    let by_path = |n, path: &Path| TaskRequest {
        after: Vec::new(),
        project: Some(ProjectSelector::Path {
            path: path.to_string_lossy().into_owned(),
        }),
        ..request(&format!("Task {n}."))
    };
    let first = engine
        .submit_task(command(1), origin(), by_path(1, &work))
        .await
        .unwrap();
    let second = engine
        .submit_task(command(2), origin(), by_path(2, &work))
        .await
        .unwrap();
    let project = task_of(&engine, bot.id, first.task)
        .await
        .project()
        .unwrap();
    assert_eq!(
        task_of(&engine, bot.id, second.task).await.project(),
        Some(project)
    );
    let projects = engine.read(|r| r.projects(None, 100)).await.unwrap();
    let opened: Vec<_> = projects
        .iter()
        .filter(|p| p.root == work.to_string_lossy())
        .collect();
    assert_eq!(opened.len(), 1, "{projects:?}");
    assert_eq!(opened[0].title, "work-here");

    // The title finds it.
    let named = TaskRequest {
        after: Vec::new(),
        project: Some(ProjectSelector::Name {
            name: "work-here".to_owned(),
        }),
        ..request("By name.")
    };
    let third = engine
        .submit_task(command(3), origin(), named)
        .await
        .unwrap();
    assert_eq!(
        task_of(&engine, bot.id, third.task).await.project(),
        Some(project)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_that_names_no_project_or_bot_files_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, _) = started(&env, SAYS, dir.path()).await;

    // What is not a project or a folder is refused, and files nothing.
    let before = bot_state(&engine, bot.id)
        .await
        .bot()
        .unwrap()
        .tasks()
        .len();
    for project in [
        ProjectSelector::Name {
            name: "nonesuch".to_owned(),
        },
        ProjectSelector::Path {
            path: dir.path().join("missing").to_string_lossy().into_owned(),
        },
        ProjectSelector::Path {
            path: "relative/path".to_owned(),
        },
    ] {
        let refused = engine
            .submit_task(
                command(9),
                origin(),
                TaskRequest {
                    after: Vec::new(),
                    project: Some(project),
                    ..request("No.")
                },
            )
            .await;
        assert!(
            matches!(refused, Err(SubmitError::ProjectNotFound(_))),
            "{refused:?}"
        );
    }
    let unknown = engine
        .submit_task(
            command(10),
            origin(),
            TaskRequest {
                after: Vec::new(),
                bot: botd_domain::BotName::new("nobody").unwrap(),
                ..request("No.")
            },
        )
        .await;
    assert!(
        matches!(&unknown, Err(SubmitError::NoSuchBot { known, .. }) if known == &["chief"]),
        "{unknown:?}"
    );
    assert_eq!(
        bot_state(&engine, bot.id)
            .await
            .bot()
            .unwrap()
            .tasks()
            .len(),
        before
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_standing_thread_reads_what_is_open_and_a_failing_delivery_backs_off() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, old) = started(&env, SAYS, dir.path()).await;
    let working = engine
        .submit_task(command(1), origin(), request("Under way."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, working, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;

    // The bot moves to a harness this server has no driver for, so its new
    // thread's turns fail before the harness takes a prompt.
    let moved = BotDecl {
        profile: botd_domain::ProfileId("elsewhere".to_owned()),
        ..bot.clone()
    };
    assert!(engine.set_bots(declared(&[&moved])).await.is_empty());
    let new = standing_of(&engine, bot.id).await;
    assert_ne!(new, old);
    // What was open when the thread was replaced is told to the new one,
    // and the old one takes no more work.
    let state = wait_until_on(&engine, new, "the restart notice", |s| {
        s.thread().is_some_and(|t| !t.inbox().is_empty())
    })
    .await;
    let inbox = state.thread().unwrap().inbox();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].source(), InboxSource::Restart);
    assert!(
        inbox[0].text().contains(&working.to_string()),
        "{}",
        inbox[0].text()
    );
    assert!(state_of(&engine, old).await.thread().unwrap().is_archived());

    // Its delivery fails, and is tried again after a pause, not at once and
    // without end.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let state = state_of(&engine, new).await;
    let attempts = state.thread().unwrap().inbox()[0].attempts();
    assert_eq!(attempts, 1, "{:?}", state.thread().unwrap().turns());
    wait_until_on(&engine, new, "a second try", |s| {
        s.thread().is_some_and(|t| t.inbox()[0].attempts() >= 2)
    })
    .await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_queued_before_a_task_is_cancelled_is_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Never finish.").await;
    let worker = running_worker(&engine, standing, task).await;
    message(&engine, standing, worker, "One more thing.")
        .await
        .unwrap();
    let waiting = wait_until_on(&engine, worker, "the message to wait", |s| {
        s.thread().is_some_and(|t| !t.inbox().is_empty())
    })
    .await;
    let waiting = waiting.thread().unwrap();
    assert_eq!(
        waiting.inbox_state(&waiting.inbox()[0]),
        InboxState::Pending
    );

    engine
        .bot_command(
            bot.id,
            command(2),
            origin(),
            BotCommand::CancelTask { task },
        )
        .await
        .unwrap();
    let state = wait_until_on(&engine, worker, "the worker's turn to end", |s| {
        s.thread()
            .is_some_and(|t| t.turns().iter().all(|turn| turn.phase().is_settled()))
    })
    .await;
    wait_no_pending_effects(&engine).await;
    // The worker stopped, and the message was given up on, not read.
    let state = state_of(&engine, worker)
        .await
        .thread()
        .cloned()
        .unwrap_or_else(|| panic!("the worker is a thread: {state:?}"));
    assert_eq!(state.turns().len(), 1, "{:?}", state.turns());
    assert_eq!(state.inbox_state(&state.inbox()[0]), InboxState::Dropped);
    // A worker whose task ended takes no more calls, and nobody may message it.
    // It is called as it is, in no turn: `message` would start one first.
    let late = engine
        .call_tool(
            worker,
            AgentTool::MessageThread,
            Some(json!({"thread": standing, "text": "Still here?"})),
        )
        .await;
    assert!(refused(&late, "stopped"), "{late:?}");
    let to_it = message(&engine, standing, worker, "Wake up.").await;
    assert!(refused(&to_it, "not a worker"), "{to_it:?}");
    engine.shutdown().await;
}

/// The first turn of a thread says its piece and ends, the second hangs.
const SAYS_THEN_HANGS: &str = "
started
say Done.
complete
---
started
hang
";

#[tokio::test(flavor = "multi_thread")]
async fn a_result_queued_before_its_task_ended_is_not_read_afterwards() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS_THEN_HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Hear back.").await;
    // The standing thread is busy with a second turn, so what comes in waits.
    support::send_on(&engine, standing, command(2), 7, "Stay busy.").await;
    support::wait_phase_on(
        &engine,
        standing,
        support::turn(7),
        botd_domain::TurnPhase::Running,
    )
    .await;
    let (worker, _) = start_worker(&engine, standing, call("Say it.", Some(task)))
        .await
        .unwrap();
    wait_until_on(&engine, worker, "the worker's turn to settle", |s| {
        s.thread().is_some_and(|t| {
            !t.turns().is_empty() && t.turns().iter().all(|turn| turn.phase().is_settled())
        })
    })
    .await;
    let waiting = wait_until_on(&engine, standing, "the worker's result", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .any(|e| matches!(e.source(), InboxSource::WorkerResult { .. }))
        })
    })
    .await;
    let waiting = waiting.thread().unwrap();
    let result = waiting
        .inbox()
        .iter()
        .find(|e| matches!(e.source(), InboxSource::WorkerResult { .. }))
        .unwrap();
    assert_eq!(waiting.inbox_state(result), InboxState::Pending);

    // The task ends, and then the standing thread is free to read.
    engine
        .bot_command(
            bot.id,
            command(3),
            origin(),
            BotCommand::CancelTask { task },
        )
        .await
        .unwrap();
    let outcome = engine
        .dispatch(
            standing,
            command(4),
            origin(),
            botd_domain::ThreadCommand::Interrupt {
                turn: support::turn(7),
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    wait_until_on(&engine, standing, "the result to be given up on", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .filter(|e| matches!(e.source(), InboxSource::WorkerResult { .. }))
                .all(|e| t.inbox_state(e) == InboxState::Dropped)
        })
    })
    .await;
    wait_no_pending_effects(&engine).await;
    let state = state_of(&engine, standing).await;
    // Reading the task and the one turn left hanging: nothing more.
    assert_eq!(state.thread().unwrap().turns().len(), 2);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_for_a_replaced_standing_thread_reaches_the_one_that_took_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, old) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Outlive the thread.").await;
    let worker = running_worker(&engine, old, task).await;

    let moved = BotDecl {
        profile: botd_domain::ProfileId("elsewhere".to_owned()),
        ..bot.clone()
    };
    assert!(engine.set_bots(declared(&[&moved])).await.is_empty());
    let new = standing_of(&engine, bot.id).await;
    assert_ne!(new, old);
    wait_until_on(&engine, old, "the old thread to be archived", |s| {
        s.thread().is_some_and(botd_domain::Thread::is_archived)
    })
    .await;

    // The worker's turn ends after the thread that started it was replaced.
    let turn = state_of(&engine, worker).await.thread().unwrap().turns()[0].id();
    engine
        .dispatch(
            worker,
            command(5),
            origin(),
            botd_domain::ThreadCommand::Interrupt { turn },
        )
        .await
        .unwrap();
    let state = wait_until_on(&engine, new, "the worker's result", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .any(|e| matches!(e.source(), InboxSource::WorkerResult { .. }))
        })
    })
    .await;
    let found = state
        .thread()
        .unwrap()
        .inbox()
        .iter()
        .find(|e| matches!(e.source(), InboxSource::WorkerResult { .. }))
        .unwrap();
    assert_eq!(
        found.source(),
        InboxSource::WorkerResult {
            task,
            thread: worker
        }
    );
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_may_message_only_its_parent_and_the_standing_thread() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Talk.").await;
    let first = running_worker(&engine, standing, task).await;
    let second = running_worker(&engine, standing, task).await;
    // A worker reaches the thread that started it, and the bot's own.
    let (child, _) = start_worker(&engine, first, call("Help.", None))
        .await
        .unwrap();
    wait_until_on(&engine, child, "the child to exist", |s| {
        s.thread().is_some()
    })
    .await;
    message(&engine, child, first, "Parent?").await.unwrap();
    message(&engine, child, standing, "Chief?").await.unwrap();
    // Not a sibling, nor a thread it started.
    let sibling = message(&engine, first, second, "Hi.").await;
    assert!(
        refused(&sibling, "only the thread that started it"),
        "{sibling:?}"
    );
    let down = message(&engine, first, child, "Hi.").await;
    assert!(
        refused(&down, "only the thread that started it"),
        "{down:?}"
    );

    // The same words in the same turn are one message.
    message(&engine, standing, first, "Once.").await.unwrap();
    message(&engine, standing, first, "Once.").await.unwrap();
    let state = wait_until_on(&engine, first, "the message", |s| {
        s.thread().is_some_and(|t| !t.inbox().is_empty())
    })
    .await;
    let said = |t: &botd_domain::Thread| {
        t.inbox()
            .iter()
            .filter(|e| e.text().ends_with("Once."))
            .count()
    };
    assert_eq!(said(state.thread().unwrap()), 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn text_an_agent_writes_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;

    // A title a client names is refused over its limit, and one made from a
    // prompt is cut to it.
    let long_title = TaskRequest {
        after: Vec::new(),
        title: Some("t".repeat(121)),
        ..request("Go.")
    };
    let refused_title = engine.submit_task(command(1), origin(), long_title).await;
    assert!(
        matches!(
            refused_title,
            Err(SubmitError::Rejected {
                what: Handed::Task,
                rejection: Rejection::TooLong {
                    field: botd_domain::TextField::Title,
                    limit: 120
                }
            })
        ),
        "{refused_title:?}"
    );
    let long_prompt = engine
        .submit_task(command(2), origin(), request(&"p".repeat(20_001)))
        .await;
    assert!(
        matches!(
            long_prompt,
            Err(SubmitError::Rejected {
                what: Handed::Task,
                rejection: Rejection::TooLong {
                    field: botd_domain::TextField::Brief,
                    ..
                }
            })
        ),
        "{long_prompt:?}"
    );
    let cut = engine
        .submit_task(command(3), origin(), request(&"w".repeat(500)))
        .await
        .unwrap();
    let cut = task_of(&engine, bot.id, cut.task).await;
    assert_eq!(cut.title().chars().count(), 120);
    wait_task(&engine, bot.id, cut.id(), "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;

    // The tools say which text is too long, and by how much it may be.
    let task = cut.id();
    let title = json!({"prompt": "Go.", "task": task, "title": "t".repeat(121)});
    let title = start_worker(&engine, standing, title).await;
    assert!(
        refused(&title, "title") && refused(&title, "120"),
        "{title:?}"
    );
    let prompt = json!({"prompt": "p".repeat(20_001), "task": task});
    let prompt = start_worker(&engine, standing, prompt).await;
    assert!(
        refused(&prompt, "prompt") && refused(&prompt, "20000"),
        "{prompt:?}"
    );
    let line = report(&engine, standing, task, "status", &"s".repeat(501)).await;
    assert!(
        refused(&line, "status line") && refused(&line, "500"),
        "{line:?}"
    );
    let sub = json!({"parent": task, "title": "t".repeat(121), "brief": "b"});
    let sub = tool(&engine, standing, AgentTool::CreateSubtask, sub).await;
    assert!(refused(&sub, "title"), "{sub:?}");
    // Nothing the refusals carried was recorded.
    let state = bot_state(&engine, bot.id).await;
    let found = state.bot().unwrap();
    assert_eq!(found.tasks().len(), 1);
    assert_eq!(found.task(task).unwrap().doing(), None);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_whose_project_was_removed_gets_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, _) = started(&env, SAYS, dir.path()).await;
    let work = dir.path().join("work-here");
    std::fs::create_dir_all(&work).unwrap();
    let by_path = |path: String| TaskRequest {
        after: Vec::new(),
        project: Some(ProjectSelector::Path { path }),
        ..request("Work.")
    };
    let path = work.to_string_lossy().into_owned();

    let first = engine
        .submit_task(command(1), origin(), by_path(path.clone()))
        .await
        .unwrap();
    let project = task_of(&engine, bot.id, first.task)
        .await
        .project()
        .unwrap();
    // A trailing slash is the same folder.
    let slashed = engine
        .submit_task(command(2), origin(), by_path(format!("{path}/")))
        .await
        .unwrap();
    assert_eq!(
        task_of(&engine, bot.id, slashed.task).await.project(),
        Some(project)
    );

    // Once the project is removed, the folder is not under it any more.
    let removed = engine
        .dispatch_project(
            project,
            command(3),
            origin(),
            botd_domain::ProjectCommand::Remove,
        )
        .await
        .unwrap();
    assert!(matches!(removed, Outcome::Accepted { .. }), "{removed:?}");
    let again = engine
        .submit_task(command(4), origin(), by_path(path.clone()))
        .await
        .unwrap();
    let fresh = task_of(&engine, bot.id, again.task)
        .await
        .project()
        .unwrap();
    assert_ne!(fresh, project);
    let projects = engine.read(|r| r.projects(None, 100)).await.unwrap();
    let live: Vec<_> = projects
        .iter()
        .filter(|p| p.root == path && !p.removed)
        .collect();
    assert_eq!(live.len(), 1, "{projects:?}");
    assert_eq!(live[0].id, fresh);
    // And it is the folder's project from then on.
    let third = engine
        .submit_task(command(5), origin(), by_path(path))
        .await
        .unwrap();
    assert_eq!(
        task_of(&engine, bot.id, third.task).await.project(),
        Some(fresh)
    );
    engine.shutdown().await;
}

/// The model a worker for a task in `folder` starts with, from a bot whose
/// file names no model when `follows`, and from one whose file names one
/// when not, under a server that gives the projects in `work` the model
/// `from-the-folder` on the profile `profile`.
async fn worker_model_in(follows: bool, profile: &str, folder: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let bot = BotDecl {
        follows_defaults: follows,
        ..bot
    };
    assert!(engine.set_bots(declared(&[&bot])).await.is_empty());
    let profile = profile.to_owned();
    engine.set_project_models(std::sync::Arc::new(move |root: &Path| {
        root.components().any(|c| c.as_os_str() == "work").then(|| {
            (
                botd_domain::ProfileId(profile.clone()),
                botd_domain::ModelSelection {
                    model: botd_domain::ModelId("from-the-folder".to_owned()),
                    options: std::collections::BTreeMap::new(),
                },
            )
        })
    }));
    let project = dir.path().join(folder);
    std::fs::create_dir_all(&project).unwrap();
    let task = engine
        .submit_task(
            command(1),
            origin(),
            TaskRequest {
                after: Vec::new(),
                project: Some(ProjectSelector::Path {
                    path: project.to_string_lossy().into_owned(),
                }),
                ..request("Go.")
            },
        )
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    let (worker, _) = start_worker(&engine, standing, call("Go.", Some(task)))
        .await
        .unwrap();
    let state = wait_until_on(&engine, worker, "the worker's thread", |s| {
        s.thread().is_some()
    })
    .await;
    let model = state.thread().unwrap().model().model.0.clone();
    engine.shutdown().await;
    model
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_takes_the_model_its_projects_folder_gives_it() {
    // The standing thread's own model is the bot's, `fake-model`.
    assert_eq!(
        worker_model_in(true, "fake", "work/shop").await,
        "from-the-folder"
    );
    // Outside the folder, the worker has its bot's model.
    assert_eq!(
        worker_model_in(true, "fake", "play/shop").await,
        "fake-model"
    );
    // A bot whose file names a model keeps it in every project.
    assert_eq!(
        worker_model_in(false, "fake", "work/shop").await,
        "fake-model"
    );
    // A folder that names a profile the server has no harness for gives
    // nothing the worker could run on.
    assert_eq!(
        worker_model_in(true, "elsewhere", "work/shop").await,
        "fake-model"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    clippy::too_many_lines,
    reason = "one story from start gate to finish gate"
)]
async fn tasks_in_order_start_and_finish_after_the_tasks_they_name() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let whole = engine
        .submit_task(command(1), origin(), request("Ship the stack."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, whole, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    let part = |title: &str, after: Value| json!({"parent": whole, "title": title, "brief": title, "after": after});
    let first = tool(
        &engine,
        standing,
        AgentTool::CreateSubtask,
        part("First PR", json!([])),
    )
    .await
    .unwrap();
    let first: TaskId = id_in(&first, "task");
    let second = tool(
        &engine,
        standing,
        AgentTool::CreateSubtask,
        part(
            "Second PR",
            json!([{"task": first, "kind": "finish_after"}]),
        ),
    )
    .await
    .unwrap();
    let second: TaskId = id_in(&second, "task");
    let docs = tool(
        &engine,
        standing,
        AgentTool::CreateSubtask,
        part("Docs", json!([])),
    )
    .await
    .unwrap();
    let docs: TaskId = id_in(&docs, "task");
    let ordered = tool(
        &engine,
        standing,
        AgentTool::OrderTask,
        json!({"task": docs, "after": second}),
    )
    .await
    .unwrap();
    assert_eq!(
        ordered["waiting_on"],
        json!([{"task": second, "kind": "start_after"}])
    );

    // The docs get no worker yet, and the refusal names the task they wait on.
    let early = start_worker(&engine, standing, json!({"task": docs, "prompt": "Write."})).await;
    assert!(
        matches!(&early, Err(ToolError::Refused(w)) if w.contains(&second.to_string())),
        "{early:?}"
    );
    // The second PR is worked on beside the first, and lands after it.
    start_worker(
        &engine,
        standing,
        json!({"task": second, "prompt": "Stack it."}),
    )
    .await
    .unwrap();
    let early = report(&engine, standing, second, "done", "Merged.").await;
    assert!(
        matches!(&early, Err(ToolError::Refused(w)) if w.contains(&first.to_string())),
        "{early:?}"
    );

    // When the first is done, the bot reads that the second may finish.
    report(&engine, standing, first, "done", "Merged.")
        .await
        .unwrap();
    let told = |freed: TaskId, words: &'static str| {
        move |s: &botd_domain::ThreadStream| -> bool {
            s.thread().is_some_and(|t| {
                t.inbox().iter().any(|e| {
                    matches!(e.source(), InboxSource::TaskOrder { task } if task == freed)
                        && e.text().contains(words)
                })
            })
        }
    };
    wait_until_on(
        &engine,
        standing,
        "the bot to read that the second PR may finish",
        told(first, "no longer waits to finish"),
    )
    .await;
    report(&engine, standing, second, "done", "Merged.")
        .await
        .unwrap();
    wait_until_on(
        &engine,
        standing,
        "the bot to read that the docs may start",
        told(second, "can start now"),
    )
    .await;
    start_worker(&engine, standing, json!({"task": docs, "prompt": "Write."}))
        .await
        .unwrap();
    engine.shutdown().await;
}

/// Repeating the same final report must release both kinds of dependent
/// exactly once, even when the standing thread has yet to read the notice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn order_report_retry_leaves_one_notice_for_both_gates() {
    use botd_domain::{OrderKind, TaskLink};

    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let first = engine
        .submit_task(command(1), origin(), request("Check draft."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, first, "draft taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    for (n, title, kind) in [
        (2, "Prepare copy", OrderKind::StartAfter),
        (3, "Review copy", OrderKind::FinishAfter),
    ] {
        let mut work = request(title);
        work.after.push(TaskLink { task: first, kind });
        engine
            .submit_task(command(n), origin(), work)
            .await
            .unwrap();
    }
    for _ in 0..2 {
        report(&engine, standing, first, "done", "Draft ready.")
            .await
            .unwrap();
        wait_no_pending_effects(&engine).await;
    }
    let state = state_of(&engine, standing).await;
    let notices = state
        .thread()
        .unwrap()
        .inbox()
        .iter()
        .filter(|entry| matches!(entry.source(), InboxSource::TaskOrder { task } if task == first))
        .map(botd_domain::InboxEntry::text)
        .collect::<Vec<_>>();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].matches("can start now").count(), 1);
    assert_eq!(notices[0].matches("no longer waits to finish").count(), 1);
    engine.shutdown().await;
}

fn seed_peer_submission(
    store: &mut botd_store::Store,
    bot_id: BotId,
) -> (TaskId, botd_domain::Origin) {
    use botd_domain::federation::{Action, Actor, Delivery, Principal, Scope, Subject};
    use botd_domain::{Address, BotEngineCommand, DaemonName, Timestamp};
    use botd_store::{Batch, Decision, PeerTask, testing::identity};
    use uuid::Uuid;

    let mac = DaemonName::new("mac").unwrap();
    let issuer = Uuid::from_u128(71);
    let remote = |name, subject| Actor {
        principal: Principal { issuer, subject },
        address: Address::new(name, &mac).unwrap(),
    };
    let scope = Scope {
        person: remote("ana", Subject::Person(Uuid::from_u128(72))),
        bots: vec![remote("reviewer", Subject::Bot(BotId::from_u128(73)))],
        recipient: Actor {
            principal: Principal {
                issuer: Uuid::from_u128(74),
                subject: Subject::Bot(bot_id),
            },
            address: Address::new("chief", identity().daemon()).unwrap(),
        },
        action: Action::HandOff,
    };
    let origin =
        identity().daemon_origin(&[scope.person.address.clone(), scope.bots[0].address.clone()]);
    let request = PeerTask {
        binding: Some(botd_store::PeerBinding {
            sender_key: [1; 32],
            receiver_key: [2; 32],
            enrollment: Uuid::from_u128(401),
            revision: std::num::NonZeroU64::MIN,
        }),
        delivery: Delivery {
            issuer,
            command: command(71),
        },
        scope,
        parent: None,
        title: "Review".into(),
        brief: "Do not run".into(),
    };
    let task = request.task_id();
    let state: BotStream = store.read(|r| r.load(bot_id)).unwrap();
    let events = state
        .decide(&BotEngineCommand::SubmitTask {
            task,
            title: request.title.clone(),
            brief: request.brief.clone(),
            project: None,
            after: vec![],
        })
        .unwrap();
    let batch = Batch {
        command: request.local_command(),
        recorded_at: Timestamp(1),
        origin: origin.clone(),
        steps: vec![],
        decision: Decision::Accept {
            events,
            effects: vec![],
        },
    };
    store
        .commit_peer_task(&request, state, batch, || Ok(()), |(), _| Ok(()))
        .unwrap();
    (task, origin)
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_drops_a_previously_queued_peer_prompt_before_starting_it() {
    use botd_domain::{InboxId, TurnId, TurnPhase};
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;
    let target = env.database();
    let bot_id = bot.id;
    let turn = TurnId::from_u128(7001);
    let item = InboxId::from_u128(7002);
    tokio::task::spawn_blocking(move || {
        use botd_domain::{EngineCommand, ItemId, ThreadStream, Timestamp};
        use botd_store::{Batch, Decision, Durability, Store};
        let mut store = Store::open(&target, Durability::Full).unwrap();
        let (task, origin) = seed_peer_submission(&mut store, bot_id);

        // Reproduce the old crash window between DeliverInbox and StartTurn.
        for (id, fact) in [
            (
                command(72),
                EngineCommand::QueueInbox {
                    item,
                    source: InboxSource::Task { task },
                    text: "Do not run".to_owned(),
                    hops: Hops::new(1),
                },
            ),
            (
                command(73),
                EngineCommand::DeliverInbox {
                    item,
                    turn,
                    prompt: ItemId::from_u128(7003),
                },
            ),
        ] {
            let state: ThreadStream = store.read(|r| r.load(standing)).unwrap();
            let events = state.decide_engine(&fact).unwrap();
            let batch = Batch {
                command: id,
                recorded_at: Timestamp(2),
                origin: origin.clone(),
                steps: vec![],
                decision: Decision::Accept {
                    events,
                    effects: vec![],
                },
            };
            store.commit(state, batch).unwrap();
        }
    })
    .await
    .unwrap();
    let mut setup = Setup::new(SAYS);
    setup.bots = declared(&[&bot]);
    let (engine, _) = env.start_setup(setup).await;
    let state = wait_until_on(
        &engine,
        standing,
        "the recovered turn to be cancelled",
        |s| {
            s.thread()
                .and_then(|t| t.turn(turn))
                .is_some_and(|t| t.phase() == TurnPhase::Cancelled)
        },
    )
    .await;
    let thread = state.thread().unwrap();
    assert_eq!(thread.turn(turn).unwrap().phase(), TurnPhase::Cancelled);
    assert_eq!(
        thread.inbox_state(thread.inbox_entry(item).unwrap()),
        InboxState::Dropped
    );
    assert_eq!(env.log_lines(), Vec::<String>::new());
    engine.shutdown().await;
}
