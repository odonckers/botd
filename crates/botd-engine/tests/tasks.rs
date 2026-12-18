//! Tasks, worker threads and the thread inbox, through a real store and the
//! fake provider: a task a client files is read by the bot's standing
//! thread, the bot starts workers and hears what they say, and ending a task
//! stops its workers.

mod support;

use std::path::Path;

use botd_domain::{
    BotCommand, BotId, BotStream, InboxSource, InboxState, ItemContent, PermissionMode, Rejection,
    StreamId, Task, TaskId, TaskPhase, TaskReport, ThreadId, ThreadRole, TurnOutcome,
};
use botd_engine::{
    BotDecl, Bots, Engine, Outcome, ProjectRef, StartWorker, SubmitError, TaskRequest, ToolError,
};
use support::{Env, PATIENCE, Setup, command, state_of, wait_no_pending_effects, wait_until_on};

#[test]
fn fake_provider() {
    support::fake_provider();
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

fn declared(bots: &[&BotDecl]) -> Bots {
    Bots {
        declared: bots.iter().map(|b| (*b).clone()).collect(),
        broken: Vec::new(),
    }
}

fn request(prompt: &str) -> TaskRequest {
    TaskRequest {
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
            ItemContent::Provider(_) => None,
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
        .submit_task(command(n), request(prompt))
        .await
        .unwrap()
        .task;
    wait_task(engine, bot, task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    task
}

fn call(prompt: &str, task: Option<TaskId>) -> StartWorker {
    StartWorker {
        prompt: prompt.to_owned(),
        task,
        title: None,
        permission_mode: None,
    }
}

/// Starts a worker for `task` as `caller` and waits until its turn runs.
async fn running_worker(engine: &Engine, caller: ThreadId, task: TaskId) -> ThreadId {
    let worker = engine
        .start_worker(caller, call("Wait.", Some(task)))
        .await
        .unwrap()
        .thread;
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
        .submit_task(command(1), request("Add a --json flag.\n\nTo bot bots."))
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
        .submit_task(command(1), request("Do the thing."))
        .await
        .unwrap();
    let again = engine
        .submit_task(command(1), request("Do the thing."))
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
        .submit_task(command(2), request("Do the thing."))
        .await
        .unwrap();
    assert_ne!(other.task, first.task);
    // A version 5 id is the engine's.
    let reserved =
        botd_domain::CommandId::from_uuid(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, b"x"));
    assert!(matches!(
        engine.submit_task(reserved, request("x")).await,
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
        .submit_task(command(1), request("Survive a restart."))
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
    // turn the stop cut short before the provider took its prompt is tried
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
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;
    let submitted = engine
        .submit_task(command(1), request("Build it."))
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

    let started_worker = engine
        .start_worker(
            standing,
            StartWorker {
                prompt: "Write the parser.".to_owned(),
                task: Some(submitted.task),
                title: None,
                permission_mode: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(started_worker.task, submitted.task);
    let worker = started_worker.thread;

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

    // The bot's thread is told what the worker said, as a turn of its own.
    let after = wait_until_on(&engine, standing, "the result to be read", |s| {
        let t = s.thread().unwrap();
        t.turns().len() == 2 && t.turns().iter().all(|turn| turn.phase().is_settled())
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
    assert_eq!(prompts(&after).len(), 2);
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
        .bot_command(bot.id, command(2), cancel)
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
        .bot_command(bot.id, command(2), cancel())
        .await
        .unwrap();

    let more = engine
        .start_worker(standing, call("More.", Some(task)))
        .await;
    assert!(refused(&more, "cancelled"), "{more:?}");
    // Cancelling it again records nothing.
    let again = engine
        .bot_command(bot.id, command(3), cancel())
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
        .bot_command(bot.id, command(4), unknown)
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
    let unnamed = engine.start_worker(standing, call("Go.", None)).await;
    assert!(refused(&unnamed, &task.to_string()), "{unnamed:?}");
    let strange = TaskId::from_u128(0x99);
    let strange = engine
        .start_worker(standing, call("Go.", Some(strange)))
        .await;
    assert!(refused(&strange, "not one of this bot's"), "{strange:?}");
    let empty = engine.start_worker(standing, call("  ", Some(task))).await;
    assert!(matches!(empty, Err(ToolError::Refused(_))));
    // Nor may a worker run in a mode wider than its parent's.
    let wide = StartWorker {
        permission_mode: Some(PermissionMode::FullAccess),
        ..call("Go.", Some(task))
    };
    let wide = engine.start_worker(standing, wide).await;
    assert!(refused(&wide, "wider"), "{wide:?}");

    let narrow = StartWorker {
        permission_mode: Some(PermissionMode::ApprovalRequired),
        ..call("Go.", Some(task))
    };
    let worker = engine.start_worker(standing, narrow).await.unwrap().thread;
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
    let other = engine.start_worker(worker, call("Go.", Some(other))).await;
    assert!(refused(&other, "serves task"), "{other:?}");
    // It may start a sibling for its own task, naming it or not.
    let sibling = engine
        .start_worker(worker, call("Help.", None))
        .await
        .unwrap();
    assert_eq!(sibling.task, task);
    let subtask = engine
        .create_subtask(worker, task, "Part".to_owned(), "A part.".to_owned())
        .await;
    assert!(
        refused(&subtask, "Only the bot's own thread"),
        "{subtask:?}"
    );
    let status = TaskReport::Status {
        line: "x".to_owned(),
    };
    let report = engine.report_task(worker, task, status).await;
    assert!(refused(&report, "Only the bot's own thread"), "{report:?}");

    // A thread that belongs to no bot has no tools.
    support::create_thread(&engine).await;
    let session = engine
        .start_worker(support::THREAD, call("Go.", None))
        .await;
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

    engine
        .message_thread(worker, standing, "Which flag?".to_owned())
        .await
        .unwrap();
    engine
        .message_thread(standing, worker, "The long one.".to_owned())
        .await
        .unwrap();
    let to_self = engine
        .message_thread(standing, standing, "Hi.".to_owned())
        .await;
    assert!(refused(&to_self, "itself"), "{to_self:?}");
    let to_session = engine
        .message_thread(standing, support::THREAD, "Hi.".to_owned())
        .await;
    assert!(matches!(to_session, Err(ToolError::Refused(_))));
    let blank = engine
        .message_thread(standing, worker, " ".to_owned())
        .await;
    assert!(matches!(blank, Err(ToolError::Refused(_))));

    let from = |sender: ThreadId, text: &'static str| {
        move |s: &botd_domain::ThreadStream| {
            s.thread().is_some_and(|t| {
                t.inbox().iter().any(|e| {
                    matches!(e.source(), InboxSource::Message { from } if from == sender)
                        && e.text() == text
                })
            })
        }
    };
    wait_until_on(
        &engine,
        standing,
        "the worker's message",
        from(worker, "Which flag?"),
    )
    .await;
    wait_until_on(
        &engine,
        worker,
        "the bot's message",
        from(standing, "The long one."),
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
        .submit_task(command(1), request("The whole."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;

    let phase = engine
        .report_task(
            standing,
            task,
            TaskReport::Status {
                line: "Reading the code.".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(phase, TaskPhase::Working);
    let found = task_of(&engine, bot.id, task).await;
    assert_eq!(found.doing(), Some("Reading the code."));

    let part = engine
        .create_subtask(
            standing,
            task,
            "A part".to_owned(),
            "Just a part.".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(
        task_of(&engine, bot.id, part).await.phase(),
        TaskPhase::Working
    );
    assert_eq!(task_of(&engine, bot.id, part).await.parent(), Some(task));

    // The whole is done only when its parts are, and the refusal says which.
    let early = engine
        .report_task(
            standing,
            task,
            TaskReport::Done {
                summary: "All of it.".to_owned(),
            },
        )
        .await;
    assert!(
        matches!(&early, Err(ToolError::Refused(w)) if w.contains(&part.to_string())),
        "{early:?}"
    );
    engine
        .report_task(
            standing,
            part,
            TaskReport::Done {
                summary: "The part.".to_owned(),
            },
        )
        .await
        .unwrap();
    let phase = engine
        .report_task(
            standing,
            task,
            TaskReport::Done {
                summary: "All of it.".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(phase, TaskPhase::Done);
    let ended = task_of(&engine, bot.id, task).await;
    assert_eq!(
        ended.outcome(),
        Some(&botd_domain::TaskOutcome::Done {
            summary: "All of it.".to_owned()
        })
    );
    assert_eq!(ended.doing(), None);
    let late = engine
        .report_task(
            standing,
            task,
            TaskReport::Status {
                line: "More.".to_owned(),
            },
        )
        .await;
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
        .submit_task(command(1), request("Take a token."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, task, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;
    let worker = engine
        .start_worker(
            standing,
            StartWorker {
                prompt: "Wait.".to_owned(),
                task: Some(task),
                title: None,
                permission_mode: None,
            },
        )
        .await
        .unwrap()
        .thread;
    wait_until_on(&engine, worker, "the worker's turn to run", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;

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
        project: Some(ProjectRef::Path(path.to_owned())),
        ..request(&format!("Task {n}."))
    };
    let first = engine
        .submit_task(command(1), by_path(1, &work))
        .await
        .unwrap();
    let second = engine
        .submit_task(command(2), by_path(2, &work))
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
        project: Some(ProjectRef::Name("work-here".to_owned())),
        ..request("By name.")
    };
    let third = engine.submit_task(command(3), named).await.unwrap();
    assert_eq!(
        task_of(&engine, bot.id, third.task).await.project(),
        Some(project)
    );

    // What is not a project or a folder is refused, and files nothing.
    let before = bot_state(&engine, bot.id)
        .await
        .bot()
        .unwrap()
        .tasks()
        .len();
    for project in [
        ProjectRef::Name("nonesuch".to_owned()),
        ProjectRef::Path(dir.path().join("missing")),
        ProjectRef::Path("relative/path".into()),
    ] {
        let refused = engine
            .submit_task(
                command(9),
                TaskRequest {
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
            TaskRequest {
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
        .submit_task(command(1), request("Under way."))
        .await
        .unwrap()
        .task;
    wait_task(&engine, bot.id, working, "the task to be taken", |t| {
        t.phase() == TaskPhase::Working
    })
    .await;

    // The bot moves to a provider this server has no driver for, so its new
    // thread's turns fail before the provider takes a prompt.
    let moved = BotDecl {
        provider: botd_domain::ProviderInstanceId("elsewhere".to_owned()),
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
