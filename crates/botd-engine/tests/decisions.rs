//! Decisions an agent raises, through a real store and the fake provider: the
//! call returns once the decision is durable, the person's answer reaches the
//! thread that asked, and a decision goes when its task does.

mod support;

use botd_domain::{
    Attention, BotCommand, DecisionAnswer, DecisionKind, DecisionState, InboxSource, InboxState,
    Rejection, ThreadCommand,
};
use botd_engine::{AgentTool, Engine, Outcome, ToolError};
use botd_store::testing::origin;
use serde_json::json;
use support::standing::{
    HANGS, HANGS_THEN_SAYS, end_turn, id_in, open_decisions, prompts, raise, refused,
    running_worker, started, tool, working_task,
};
use support::{Env, command, state_of, wait_no_pending_effects, wait_until_on};

#[test]
fn fake_provider() {
    support::fake_provider();
}

async fn answer(
    engine: &Engine,
    thread: botd_domain::ThreadId,
    n: u128,
    decision: botd_domain::DecisionId,
    answer: DecisionAnswer,
) -> Outcome {
    engine
        .dispatch(
            thread,
            command(n),
            origin(),
            ThreadCommand::AnswerDecision { decision, answer },
        )
        .await
        .unwrap()
}

fn choose(option: &str) -> DecisionAnswer {
    DecisionAnswer::Choose {
        option: option.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_is_durable_when_the_call_returns_and_its_answer_reaches_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS_THEN_SAYS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Cut the release.").await;

    let decision = raise(
        &engine,
        standing,
        json!({"question": "Which branch?", "options": ["main", "dev"], "task": task}),
    )
    .await
    .unwrap();

    // The decision is in the log already, with what was asked.
    let open = open_decisions(&engine, standing).await;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id(), decision);
    assert_eq!(open[0].question(), "Which branch?");
    assert_eq!(open[0].options(), ["main", "dev"]);
    assert_eq!(open[0].task(), Some(task));
    assert_eq!(*open[0].kind(), DecisionKind::Question);

    let outcome = answer(&engine, standing, 20, decision, choose("dev")).await;
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    assert_eq!(open_decisions(&engine, standing).await, []);

    // The answer is a message the thread reads in a turn of its own, the
    // next one.
    end_turn(&engine, standing).await;
    let state = wait_until_on(&engine, standing, "the answer to be read", |s| {
        s.thread().is_some_and(|t| {
            t.inbox().iter().any(|e| {
                matches!(e.source(), InboxSource::Answer { .. })
                    && t.inbox_state(e) == InboxState::Delivered
            })
        })
    })
    .await;
    let texts = prompts(&state);
    let read = texts
        .iter()
        .find(|t| t.contains("The person answered your decision"))
        .unwrap_or_else(|| panic!("{texts:?}"));
    assert!(read.contains(&decision.to_string()), "{read}");
    assert!(
        read.contains("Which branch?") && read.contains("dev"),
        "{read}"
    );
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn raising_the_same_decision_in_a_turn_again_answers_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _, standing) = started(&env, HANGS, dir.path()).await;
    let ask = json!({"question": "Ship it?", "options": ["yes", "no"]});
    let first = raise(&engine, standing, ask.clone()).await.unwrap();
    let again = raise(&engine, standing, ask).await.unwrap();
    assert_eq!(first, again);
    let other = raise(&engine, standing, json!({"question": "Ship it now?"}))
        .await
        .unwrap();
    assert_ne!(first, other);
    assert_eq!(open_decisions(&engine, standing).await.len(), 2);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_survives_a_restart_and_its_answer_still_reaches_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let decision = raise(
        &engine,
        standing,
        json!({"question": "Which?", "options": ["a"]}),
    )
    .await
    .unwrap();
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    let mut setup = support::Setup::new(HANGS);
    setup.bots = support::standing::declared(&[&bot]);
    let (engine, _) = env.start_setup(setup).await;
    let open = open_decisions(&engine, standing).await;
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].id(), decision);
    let outcome = answer(&engine, standing, 20, decision, choose("a")).await;
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    wait_until_on(&engine, standing, "the answer to be read", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .any(|e| t.inbox_state(e) == InboxState::Delivered)
        })
    })
    .await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_asks_about_its_own_task_and_its_answer_reaches_the_worker() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS_THEN_SAYS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Build it.").await;
    let started_worker = tool(
        &engine,
        standing,
        AgentTool::StartWorker,
        json!({"prompt": "Write the parser.", "task": task}),
    )
    .await
    .unwrap();
    let worker: botd_domain::ThreadId = id_in(&started_worker, "thread");
    wait_until_on(&engine, worker, "the worker's turn to run", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;

    // The worker leaves `task` out, and the decision is its task's.
    let asked = tool(
        &engine,
        worker,
        AgentTool::RaiseDecision,
        json!({"question": "Tabs or spaces?", "options": ["tabs", "spaces"]}),
    )
    .await
    .unwrap();
    assert_eq!(asked["task"], json!(task));
    let decision: botd_domain::DecisionId = id_in(&asked, "decision");
    assert_eq!(open_decisions(&engine, worker).await[0].task(), Some(task));
    assert_eq!(open_decisions(&engine, standing).await, []);

    answer(&engine, worker, 30, decision, choose("spaces")).await;
    end_turn(&engine, worker).await;
    let state = wait_until_on(&engine, worker, "the worker to read the answer", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .any(|e| t.inbox_state(e) == InboxState::Delivered)
        })
    })
    .await;
    assert!(
        prompts(&state)
            .iter()
            .any(|t| t.contains("The person answered your decision") && t.contains("spaces")),
        "{:?}",
        prompts(&state)
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_decisions_of_a_task_are_withdrawn_when_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Build it.").await;
    let worker = running_worker(&engine, standing, task).await;
    let by_worker = raise(&engine, worker, json!({"question": "Tabs?"}))
        .await
        .unwrap();
    let by_bot = raise(
        &engine,
        standing,
        json!({"question": "About it?", "task": task}),
    )
    .await
    .unwrap();
    let unrelated = raise(&engine, standing, json!({"question": "Unrelated?"}))
        .await
        .unwrap();

    engine
        .bot_command(
            bot.id,
            command(2),
            origin(),
            BotCommand::CancelTask { task },
        )
        .await
        .unwrap();

    wait_until_on(
        &engine,
        worker,
        "the worker's decision to be withdrawn",
        |s| {
            s.thread()
                .and_then(|t| t.decision(by_worker))
                .is_some_and(|d| *d.state() == DecisionState::Withdrawn)
        },
    )
    .await;
    wait_until_on(
        &engine,
        standing,
        "the bot's decision to be withdrawn",
        |s| {
            s.thread()
                .and_then(|t| t.decision(by_bot))
                .is_some_and(|d| *d.state() == DecisionState::Withdrawn)
        },
    )
    .await;
    // A decision that belongs to no task stays.
    let open = open_decisions(&engine, standing).await;
    assert_eq!(
        open.iter()
            .map(botd_domain::Decision::id)
            .collect::<Vec<_>>(),
        [unrelated]
    );
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_names_only_a_task_the_caller_may() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "One.").await;
    // A task that is filed and not yet read is open.
    let other = engine
        .submit_task(command(2), origin(), support::standing::request("Two."))
        .await
        .unwrap()
        .task;
    let worker = running_worker(&engine, standing, task).await;

    let elsewhere = raise(&engine, worker, json!({"question": "Q?", "task": other})).await;
    assert!(refused(&elsewhere, "serves task"), "{elsewhere:?}");
    // Naming its own task is the same as leaving it out.
    raise(&engine, worker, json!({"question": "Q?", "task": task}))
        .await
        .unwrap();
    let unknown = botd_domain::TaskId::from_u128(0xdead);
    let missing = raise(
        &engine,
        standing,
        json!({"question": "Q?", "task": unknown}),
    )
    .await;
    assert!(
        refused(&missing, "not one of this bot's open tasks"),
        "{missing:?}"
    );
    engine
        .bot_command(
            bot.id,
            command(5),
            origin(),
            BotCommand::CancelTask { task: other },
        )
        .await
        .unwrap();
    let ended = raise(&engine, standing, json!({"question": "Q?", "task": other})).await;
    assert!(
        refused(&ended, "not one of this bot's open tasks"),
        "{ended:?}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_has_a_bounded_question_options_and_count() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _, standing) = started(&env, HANGS, dir.path()).await;

    let empty = raise(&engine, standing, json!({"question": "  "})).await;
    assert!(matches!(empty, Err(ToolError::Refused(_))), "{empty:?}");
    let long = raise(&engine, standing, json!({"question": "q".repeat(1001)})).await;
    assert!(refused(&long, "1000"), "{long:?}");
    let many: Vec<String> = (0..9).map(|n| n.to_string()).collect();
    let too_many = raise(
        &engine,
        standing,
        json!({"question": "Q?", "options": many}),
    )
    .await;
    assert!(refused(&too_many, "at most 8"), "{too_many:?}");
    let wide = raise(
        &engine,
        standing,
        json!({"question": "Q?", "options": ["o".repeat(121)]}),
    )
    .await;
    assert!(refused(&wide, "120"), "{wide:?}");
    assert_eq!(open_decisions(&engine, standing).await, []);

    for n in 0..16 {
        raise(&engine, standing, json!({"question": format!("Q{n}?")}))
            .await
            .unwrap();
    }
    let over = raise(&engine, standing, json!({"question": "One more?"})).await;
    assert!(refused(&over, "16 decisions"), "{over:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_is_taken_back_once_and_only_by_the_thread_that_raised_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, standing) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "One.").await;
    let worker = running_worker(&engine, standing, task).await;
    let mine = raise(&engine, standing, json!({"question": "Mine?"}))
        .await
        .unwrap();
    let theirs = raise(&engine, worker, json!({"question": "Theirs?"}))
        .await
        .unwrap();

    // Another thread's decision is not this thread's to take back.
    let stolen = tool(
        &engine,
        standing,
        AgentTool::WithdrawDecision,
        json!({"decision": theirs}),
    )
    .await;
    assert!(refused(&stolen, "not found"), "{stolen:?}");

    let withdraw = || {
        tool(
            &engine,
            standing,
            AgentTool::WithdrawDecision,
            json!({"decision": mine}),
        )
    };
    assert_eq!(withdraw().await.unwrap(), json!({"withdrawn": true}));
    assert_eq!(withdraw().await.unwrap(), json!({"withdrawn": true}));
    assert_eq!(open_decisions(&engine, standing).await, []);
    assert_eq!(open_decisions(&engine, worker).await.len(), 1);

    // An answered decision cannot be taken back.
    let answered = raise(&engine, standing, json!({"question": "Done?"}))
        .await
        .unwrap();
    answer(
        &engine,
        standing,
        40,
        answered,
        DecisionAnswer::Text {
            text: "yes".to_owned(),
        },
    )
    .await;
    let late = tool(
        &engine,
        standing,
        AgentTool::WithdrawDecision,
        json!({"decision": answered}),
    )
    .await;
    assert!(refused(&late, "already answered"), "{late:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_answers_only_what_is_open_and_a_choice_is_one_of_the_options() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _, standing) = started(&env, HANGS, dir.path()).await;
    let decision = raise(
        &engine,
        standing,
        json!({"question": "Which?", "options": ["a", "b"]}),
    )
    .await
    .unwrap();

    let wrong = answer(&engine, standing, 50, decision, choose("c")).await;
    assert!(
        matches!(wrong, Outcome::Rejected(Rejection::OptionNotOffered { .. })),
        "{wrong:?}"
    );
    let unknown = answer(
        &engine,
        standing,
        51,
        botd_domain::DecisionId::from_u128(0xbad),
        choose("a"),
    )
    .await;
    assert!(
        matches!(unknown, Outcome::Rejected(Rejection::NoSuchDecision { .. })),
        "{unknown:?}"
    );
    // The same answer under another command id holds, with one answer item.
    answer(&engine, standing, 52, decision, choose("a")).await;
    let again = answer(&engine, standing, 53, decision, choose("a")).await;
    assert!(matches!(again, Outcome::Accepted { .. }), "{again:?}");
    let other = answer(&engine, standing, 54, decision, choose("b")).await;
    assert!(
        matches!(other, Outcome::Rejected(Rejection::DecisionNotOpen { .. })),
        "{other:?}"
    );
    let state = state_of(&engine, standing).await;
    let answers = state
        .thread()
        .unwrap()
        .inbox()
        .iter()
        .filter(|e| matches!(e.source(), InboxSource::Answer { .. }))
        .count();
    assert_eq!(answers, 1);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_is_a_step_of_the_activity_log() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _, standing) = started(&env, HANGS, dir.path()).await;
    let decision = raise(
        &engine,
        standing,
        json!({"question": "Which?", "options": ["a"]}),
    )
    .await
    .unwrap();
    answer(&engine, standing, 60, decision, choose("a")).await;
    assert!(
        engine.flush_steps(support::PATIENCE).await,
        "the steps were not written"
    );
    let steps = env
        .session()
        .column("SELECT kind || ':' || phase FROM steps WHERE kind LIKE 'decision.%' ORDER BY id");
    assert_eq!(steps, ["decision.raised:start", "decision.answered:end"]);
    engine.shutdown().await;
}

#[test]
fn an_attention_kind_is_not_a_question() {
    let kind = DecisionKind::Attention {
        cause: Attention::MemoryUnreachable,
    };
    assert_ne!(kind, DecisionKind::Question);
    assert_eq!(kind.attention(), Some(Attention::MemoryUnreachable));
}

/// What a replaced standing thread asked is still wanted: the person's answer
/// has to reach a thread that reads it.
#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_standing_thread_asks_its_open_questions_again_on_the_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, bot, old) = started(&env, HANGS, dir.path()).await;
    let task = working_task(&engine, bot.id, 1, "Cut the release.").await;
    let asked = raise(
        &engine,
        old,
        json!({"question": "Which branch?", "options": ["main", "dev"], "task": task}),
    )
    .await
    .unwrap();

    let moved = botd_engine::BotDecl {
        provider: botd_domain::ProviderInstanceId("elsewhere".to_owned()),
        ..bot.clone()
    };
    assert!(
        engine
            .set_bots(support::standing::declared(&[&moved]))
            .await
            .is_empty()
    );
    let new = support::standing::standing_of(&engine, bot.id).await;
    assert_ne!(new, old);
    wait_until_on(&engine, old, "the old thread to be archived", |s| {
        s.thread().is_some_and(botd_domain::Thread::is_archived)
    })
    .await;
    wait_no_pending_effects(&engine).await;

    // The old thread asks nothing, and the new one asks what it asked.
    assert_eq!(open_decisions(&engine, old).await, []);
    let open = open_decisions(&engine, new).await;
    let [again] = &open[..] else {
        panic!("{open:?}");
    };
    assert_ne!(again.id(), asked);
    assert_eq!(again.question(), "Which branch?");
    assert_eq!(again.options(), ["main", "dev"]);
    assert_eq!(again.task(), Some(task));

    // Its answer is read by the thread that is the bot now.
    let outcome = answer(&engine, new, 30, again.id(), choose("dev")).await;
    assert!(matches!(outcome, Outcome::Accepted { .. }), "{outcome:?}");
    wait_until_on(&engine, new, "the answer to be queued", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .any(|e| matches!(e.source(), InboxSource::Answer { .. }))
        })
    })
    .await;
    engine.shutdown().await;
}

/// The id of a call comes from its words, each with its length, so words
/// cannot be moved from one to the next to make the same call.
#[tokio::test(flavor = "multi_thread")]
async fn two_questions_whose_options_run_together_are_two_questions() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _, standing) = started(&env, HANGS, dir.path()).await;
    let first = raise(
        &engine,
        standing,
        json!({"question": "Which?", "options": ["a\u{0}b", "c"]}),
    )
    .await
    .unwrap();
    let second = raise(
        &engine,
        standing,
        json!({"question": "Which?", "options": ["a", "b\u{0}c"]}),
    )
    .await
    .unwrap();
    assert_ne!(first, second);
    assert_eq!(open_decisions(&engine, standing).await.len(), 2);
    engine.shutdown().await;
}
