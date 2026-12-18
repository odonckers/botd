//! Captures, through a real store and the fake provider: a thought a person
//! hands a bot is stored, read by its standing thread and filed once, and
//! one the bot reads and does not file is raised for the person.

mod support;

use botd_domain::{
    Attention, BotName, DecisionKind, Filed, InboxId, InboxSource, InboxState, ProjectId,
    ProjectSelector, Rejection, TaskPhase, ThreadCommand,
};
use botd_engine::{AgentTool, BotDecl, CaptureRequest, EngineError, Handed, SubmitError};
use botd_store::testing::origin;
use serde_json::json;
use support::standing::{
    HANGS, SAYS, SAYS_THEN_HANGS, bot_state, declared, id_in, open_decisions, prompts, refused,
    running_worker, standing_of, started, tool, working_task,
};
use support::{Env, command, state_of, wait_no_pending_effects, wait_until_on};

#[test]
fn fake_provider() {
    support::fake_provider();
}

fn thought(text: &str) -> CaptureRequest {
    CaptureRequest {
        bot: BotName::new("chief").unwrap(),
        text: text.to_owned(),
        project: None,
    }
}

/// What the bot has not filed.
async fn unfiled(engine: &botd_engine::Engine, bot: botd_domain::BotId) -> Vec<InboxId> {
    bot_state(engine, bot)
        .await
        .bot()
        .unwrap()
        .unfiled_captures()
        .iter()
        .map(|c| c.id())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thought_is_stored_then_read_by_the_standing_thread_with_what_to_do_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Cut the release.").await;

    let captured = engine
        .capture(
            command(2),
            origin(),
            thought("The changelog needs a security note."),
        )
        .await
        .unwrap();
    assert_eq!(captured.bot, bot.id);
    // It is stored before anyone read it, and stays unfiled until filed.
    assert_eq!(unfiled(&engine, bot.id).await, [captured.capture]);

    let state = wait_until_on(&engine, standing, "the thought to be read", |s| {
        s.thread().is_some_and(|t| {
            t.inbox().iter().any(|e| {
                matches!(e.source(), InboxSource::Capture { .. })
                    && t.inbox_state(e) == InboxState::Delivered
            })
        })
    })
    .await;
    let texts = prompts(&state);
    let read = texts
        .iter()
        .find(|t| t.contains("The changelog needs a security note."))
        .unwrap_or_else(|| panic!("{texts:?}"));
    assert!(read.contains(&captured.capture.to_string()), "{read}");
    assert!(read.contains("file_capture"), "{read}");
    // The bot is told which tasks it may file the thought under.
    assert!(read.contains(&task.to_string()), "{read}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn handing_over_the_same_thought_again_stores_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;
    let first = engine
        .capture(command(1), origin(), thought("Buy milk."))
        .await
        .unwrap();
    let again = engine
        .capture(command(1), origin(), thought("Buy milk."))
        .await
        .unwrap();
    assert_eq!(first, again);
    let other = engine
        .capture(command(2), origin(), thought("Buy milk."))
        .await
        .unwrap();
    assert_ne!(other.capture, first.capture);
    assert_eq!(unfiled(&engine, bot.id).await.len(), 2);
    wait_until_on(&engine, standing, "both to be queued", |s| {
        s.thread().is_some_and(|t| t.inbox().len() == 2)
    })
    .await;
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thought_for_no_bot_or_with_no_words_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _, _) = started(&env, SAYS, dir.path()).await;

    let nobody = CaptureRequest {
        bot: BotName::new("ghost").unwrap(),
        ..thought("hello")
    };
    assert!(matches!(
        engine.capture(command(1), origin(), nobody).await,
        Err(SubmitError::NoSuchBot { .. })
    ));
    assert!(matches!(
        engine.capture(command(2), origin(), thought("  ")).await,
        Err(SubmitError::Rejected {
            what: Handed::Thought,
            rejection: Rejection::EmptyMessage
        })
    ));
    assert!(matches!(
        engine
            .capture(command(3), origin(), thought(&"x".repeat(20_001)))
            .await,
        Err(SubmitError::Rejected {
            what: Handed::Thought,
            rejection: Rejection::TooLong { .. }
        })
    ));
    let lost = CaptureRequest {
        project: Some(ProjectSelector::Name {
            name: "no such project".to_owned(),
        }),
        ..thought("hello")
    };
    assert!(matches!(
        engine.capture(command(4), origin(), lost).await,
        Err(SubmitError::ProjectNotFound(_))
    ));
    let reserved =
        botd_domain::CommandId::from_uuid(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, b"x"));
    assert!(matches!(
        engine.capture(reserved, origin(), thought("hello")).await,
        Err(SubmitError::Engine(EngineError::ReservedCommandId(_)))
    ));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thought_is_filed_as_a_note_a_subtask_or_a_task() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Cut the release.").await;
    let note = engine
        .capture(command(2), origin(), thought("Mention the fix."))
        .await
        .unwrap();
    let part = engine
        .capture(command(3), origin(), thought("Also update the docs."))
        .await
        .unwrap();
    let own = engine
        .capture(command(4), origin(), thought("Water the plants."))
        .await
        .unwrap();

    let noted = tool(
        &engine,
        standing,
        AgentTool::FileCapture,
        json!({"capture": note.capture, "filing": "note", "task": task}),
    )
    .await
    .unwrap();
    assert_eq!(noted, json!({"filed": "note", "task": task}));
    let found = bot_state(&engine, bot.id).await;
    let journal = found.bot().unwrap().task(task).unwrap().journal().to_vec();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].line, "Mention the fix.");
    assert_eq!(journal[0].kind, botd_domain::JournalKind::Note);

    let subtask = tool(
        &engine,
        standing,
        AgentTool::FileCapture,
        json!({"capture": part.capture, "filing": "subtask", "task": task,
               "title": "Docs", "text": "Update the docs for the release."}),
    )
    .await
    .unwrap();
    let sub: botd_domain::TaskId = id_in(&subtask, "task");
    let made = bot_state(&engine, bot.id).await;
    let made = made.bot().unwrap().task(sub).unwrap().clone();
    assert_eq!(made.parent(), Some(task));
    assert_eq!(made.phase(), TaskPhase::Working);
    assert_eq!(made.title(), "Docs");
    assert_eq!(made.brief(), "Update the docs for the release.");

    let own_task = tool(
        &engine,
        standing,
        AgentTool::FileCapture,
        json!({"capture": own.capture, "filing": "task"}),
    )
    .await
    .unwrap();
    let id: botd_domain::TaskId = id_in(&own_task, "task");
    let made = bot_state(&engine, bot.id).await;
    let made = made.bot().unwrap().task(id).unwrap().clone();
    assert_eq!(made.parent(), None);
    assert_eq!(made.phase(), TaskPhase::Working);
    assert_eq!(made.brief(), "Water the plants.");
    assert_eq!(made.title(), "Water the plants.");
    assert_eq!(unfiled(&engine, bot.id).await, []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_made_from_a_thought_runs_in_the_project_it_named() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let project: ProjectId = {
        let p = bot_state(&engine, bot.id).await;
        p.bot().unwrap().standing().unwrap().spec.project
    };
    let selector = ProjectSelector::Name {
        name: engine
            .read(move |r| r.projects(None, 100))
            .await
            .unwrap()
            .into_iter()
            .find(|p| p.id == project)
            .unwrap()
            .title,
    };
    let captured = engine
        .capture(
            command(1),
            origin(),
            CaptureRequest {
                project: Some(selector),
                ..thought("Look at the build.")
            },
        )
        .await
        .unwrap();
    let filed = tool(
        &engine,
        standing,
        AgentTool::FileCapture,
        json!({"capture": captured.capture, "filing": "task"}),
    )
    .await
    .unwrap();
    let id: botd_domain::TaskId = id_in(&filed, "task");
    let state = bot_state(&engine, bot.id).await;
    assert_eq!(
        state.bot().unwrap().task(id).unwrap().project(),
        Some(project)
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn filing_again_the_same_way_answers_the_same_task_and_another_way_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Cut the release.").await;
    let captured = engine
        .capture(command(2), origin(), thought("A thought."))
        .await
        .unwrap();
    let file = |filing: &str| {
        tool(
            &engine,
            standing,
            AgentTool::FileCapture,
            json!({"capture": captured.capture, "filing": filing, "task": task}),
        )
    };

    let first = file("subtask").await.unwrap();
    assert_eq!(file("subtask").await.unwrap(), first);
    let note = file("note").await;
    assert!(refused(&note, "already filed"), "{note:?}");
    let own = file("task").await;
    assert!(refused(&own, "already filed"), "{own:?}");
    let tasks = bot_state(&engine, bot.id)
        .await
        .bot()
        .unwrap()
        .tasks()
        .len();
    assert_eq!(tasks, 2, "the task and the one subtask");
    assert_eq!(
        bot_state(&engine, bot.id)
            .await
            .bot()
            .unwrap()
            .capture(captured.capture)
            .unwrap()
            .filed(),
        Some(Filed::Subtask {
            task: id_in(&first, "task")
        })
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn filing_names_a_capture_and_a_task_that_are_the_bots() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Cut the release.").await;
    let captured = engine
        .capture(command(2), origin(), thought("A thought."))
        .await
        .unwrap();
    let file = |arguments| tool(&engine, standing, AgentTool::FileCapture, arguments);

    let unknown = file(json!({"capture": InboxId::from_u128(9), "filing": "task"})).await;
    assert!(refused(&unknown, "not one of this bot's"), "{unknown:?}");
    let no_task = file(json!({"capture": captured.capture, "filing": "note"})).await;
    assert!(refused(&no_task, "name it with `task`"), "{no_task:?}");
    assert!(
        refused(&no_task, &task.to_string()),
        "it lists the open tasks"
    );
    let wrong = file(json!({"capture": captured.capture, "filing": "note",
               "task": botd_domain::TaskId::from_u128(0xdead)}))
    .await;
    assert!(
        refused(&wrong, "not one of this bot's open tasks"),
        "{wrong:?}"
    );
    let empty =
        file(json!({"capture": captured.capture, "filing": "note", "task": task, "text": " "}))
            .await
            .unwrap();
    // Empty words are the thought's own.
    assert_eq!(empty["filed"], "note");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_cannot_file_a_thought() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "One.").await;
    let worker = running_worker(&engine, standing, task).await;
    let captured = engine
        .capture(command(2), origin(), thought("A thought."))
        .await
        .unwrap();
    let attempt = tool(
        &engine,
        worker,
        AgentTool::FileCapture,
        json!({"capture": captured.capture, "filing": "task"}),
    )
    .await;
    assert!(
        refused(&attempt, "Only the bot's own thread"),
        "{attempt:?}"
    );
    assert_eq!(unfiled(&engine, bot.id).await, [captured.capture]);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thought_the_bot_reads_and_does_not_file_needs_the_person_until_it_is_filed() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS_THEN_HANGS, dir.path()).await;
    let captured = engine
        .capture(command(1), origin(), thought("Call the dentist."))
        .await
        .unwrap();

    // The bot's turn ends and it filed nothing.
    let cause = Attention::CaptureUnfiled {
        capture: captured.capture,
    };
    let open = loop {
        let open = open_decisions(&engine, standing).await;
        if !open.is_empty() {
            break open;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    assert_eq!(open.len(), 1);
    assert_eq!(*open[0].kind(), DecisionKind::Attention { cause });
    assert!(
        open[0].question().contains("Call the dentist."),
        "{}",
        open[0].question()
    );
    assert!(
        open[0].question().contains("chief"),
        "{}",
        open[0].question()
    );

    // Filing it clears the item.
    tool(
        &engine,
        standing,
        AgentTool::FileCapture,
        json!({"capture": captured.capture, "filing": "task"}),
    )
    .await
    .unwrap();
    wait_until_on(&engine, standing, "the item to clear", |s| {
        s.thread()
            .is_some_and(|t| t.open_decisions().next().is_none())
    })
    .await;
    wait_no_pending_effects(&engine).await;
    assert_eq!(unfiled(&engine, bot.id).await, []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thought_filed_before_the_bot_reads_it_is_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    // The bot is busy with a task that never ends its turn.
    working_task(&engine, bot.id, 1, "Never finish.").await;
    let captured = engine
        .capture(command(2), origin(), thought("Not now."))
        .await
        .unwrap();
    let waiting = wait_until_on(&engine, standing, "the thought to wait", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .any(|e| matches!(e.source(), InboxSource::Capture { .. }))
        })
    })
    .await;
    let held = waiting.thread().unwrap();
    let entry = held
        .inbox()
        .iter()
        .find(|e| matches!(e.source(), InboxSource::Capture { .. }))
        .unwrap();
    assert_eq!(held.inbox_state(entry), InboxState::Pending);

    tool(
        &engine,
        standing,
        AgentTool::FileCapture,
        json!({"capture": captured.capture, "filing": "task"}),
    )
    .await
    .unwrap();
    // The turn ends, and what the bot would have read is given up.
    let busy = held.in_flight_turn().unwrap().id();
    engine
        .dispatch(
            standing,
            command(3),
            origin(),
            ThreadCommand::Interrupt { turn: busy },
        )
        .await
        .unwrap();
    wait_until_on(&engine, standing, "the thought to be given up", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .filter(|e| matches!(e.source(), InboxSource::Capture { .. }))
                .all(|e| t.inbox_state(e) == InboxState::Dropped)
        })
    })
    .await;
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thought_handed_over_as_the_server_stops_is_read_once_after_it_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, SAYS, dir.path()).await;
    let captured = engine
        .capture(command(1), origin(), thought("Survive a restart."))
        .await
        .unwrap();
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    let mut setup = support::Setup::new(SAYS);
    setup.bots = declared(&[&bot]);
    let (engine, _) = env.start_setup(setup).await;
    wait_until_on(&engine, standing, "the thought to be read", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .any(|e| t.inbox_state(e) == InboxState::Delivered)
        })
    })
    .await;
    wait_no_pending_effects(&engine).await;
    let state = state_of(&engine, standing).await;
    let reads = state
        .thread()
        .unwrap()
        .inbox()
        .iter()
        .filter(|e| {
            e.source()
                == InboxSource::Capture {
                    capture: captured.capture,
                }
        })
        .count();
    assert_eq!(reads, 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_standing_thread_is_handed_the_thoughts_not_yet_filed() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, old) = started(&env, HANGS, dir.path()).await;
    working_task(&engine, bot.id, 1, "Never finish.").await;
    let waiting = engine
        .capture(command(2), origin(), thought("Still unfiled."))
        .await
        .unwrap();
    let filed = engine
        .capture(command(3), origin(), thought("Already filed."))
        .await
        .unwrap();
    tool(
        &engine,
        old,
        AgentTool::FileCapture,
        json!({"capture": filed.capture, "filing": "task"}),
    )
    .await
    .unwrap();

    let moved = BotDecl {
        provider: botd_domain::ProviderInstanceId("elsewhere".to_owned()),
        ..bot.clone()
    };
    assert!(engine.set_bots(declared(&[&moved])).await.is_empty());
    let new = standing_of(&engine, bot.id).await;
    assert_ne!(new, old);
    let state = wait_until_on(&engine, new, "the thoughts to be handed over", |s| {
        s.thread().is_some_and(|t| !t.inbox().is_empty())
    })
    .await;
    let sources: Vec<InboxSource> = state
        .thread()
        .unwrap()
        .inbox()
        .iter()
        .map(botd_domain::InboxEntry::source)
        .filter(|s| matches!(s, InboxSource::Capture { .. }))
        .collect();
    assert_eq!(
        sources,
        [InboxSource::Capture {
            capture: waiting.capture
        }]
    );
    engine.shutdown().await;
}
