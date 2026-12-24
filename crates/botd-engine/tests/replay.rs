//! Export only this test's disposable, synthetic store for the offline replay.
//! The harness is scripted. The engine, decision checks and database are real.

mod support;

use botd_domain::{
    BotCommand, DecisionAnswer, DecisionId, TaskId, ThreadCommand, ThreadId, TurnOutcome, TurnPhase,
};
use botd_engine::{AgentTool, Engine};
use botd_store::{Outcome, testing::origin};
use serde_json::json;
use support::standing::{bot_state, id_in, open_decisions, tool};
use support::team::{ALICE, answer, working_task};
use support::{Env, command, wait_no_pending_effects, wait_until_on};

#[test]
fn fake_harness() {
    support::fake_harness();
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_history() {
    tokio::join!(capture("ridge", false), capture("river", true));
}

const FAIL_AFTER_ANSWER: &str = "started\nask inspect\ndie 1\n";

async fn capture(host: &str, fail_worker: bool) {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let start = |script: &str| {
        let mut setup = support::Setup::new(script);
        setup.tool_endpoint = Some("http://127.0.0.1:1/mcp".to_owned());
        let alice = support::team::member(
            dir.path(),
            "alice",
            ALICE,
            "[access]\nask_before = [\"start_worker\"]\n",
        );
        setup.bots = support::standing::declared(&[&alice]);
        env.start_setup(setup)
    };
    let (engine, _) = start(support::standing::HANGS_THREE_TIMES).await;
    let parent = support::standing::standing_of(&engine, ALICE).await;
    let task = working_task(&engine, ALICE, "alice", 1).await;
    let mut deferred = support::standing::request("Follow up.");
    deferred.bot = botd_domain::BotName::new("alice").unwrap();
    deferred.after.push(botd_domain::TaskLink {
        task,
        kind: botd_domain::OrderKind::StartAfter,
    });
    engine
        .submit_task(command(2), origin(), deferred)
        .await
        .unwrap();
    let waiting = tool(
        &engine,
        parent,
        AgentTool::StartWorker,
        json!({"prompt":"Check the fixture.", "task":task}),
    )
    .await
    .unwrap();
    let decision: DecisionId = id_in(&waiting, "decision");
    let log = engine.log_id();
    assert_eq!(open_decisions(&engine, parent).await.len(), 1);
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    let (engine, _) = start(if fail_worker {
        FAIL_AFTER_ANSWER
    } else {
        support::standing::HANGS_THREE_TIMES
    })
    .await;
    assert_eq!(engine.log_id(), log);
    assert_eq!(support::standing::standing_of(&engine, ALICE).await, parent);
    assert_eq!(open_decisions(&engine, parent).await.len(), 1);
    answer(&engine, parent, 61, decision, "approve").await;
    let conflict = engine
        .dispatch(
            parent,
            command(62),
            origin(),
            ThreadCommand::AnswerDecision {
                decision,
                answer: DecisionAnswer::Choose {
                    option: "deny".into(),
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(conflict, Outcome::Rejected { .. }));
    let worker = settle_worker(&engine, task, fail_worker).await;
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;

    let (engine, _) = start(FAIL_AFTER_ANSWER).await;
    support::create_thread(&engine).await;
    support::send(&engine, 0, "inspect").await;
    let state = support::wait_phase(&engine, support::turn(0), TurnPhase::WaitingOnUser).await;
    support::answer(&engine, 99, state.thread().unwrap().requests()[0].id()).await;
    support::wait_phase(&engine, support::turn(0), TurnPhase::Failed).await;
    wait_no_pending_effects(&engine).await;
    assert_eq!(engine.log_id(), log);
    assert_eq!(
        support::count_lines(&env, "start_turn Check the fixture."),
        1
    );
    export(&engine, host, worker).await;
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;
}

async fn settle_worker(engine: &Engine, task: TaskId, fail_worker: bool) -> ThreadId {
    let until = std::time::Instant::now() + support::PATIENCE;
    let worker = loop {
        let bots = bot_state(engine, ALICE).await;
        if let Some(worker) = bots.bot().unwrap().task(task).unwrap().workers().first() {
            break worker.thread;
        }
        assert!(std::time::Instant::now() < until, "missing approved worker");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    if fail_worker {
        let state = wait_until_on(engine, worker, "worker approval", |s| {
            s.thread().is_some_and(|t| !t.requests().is_empty())
        })
        .await;
        let request = state.thread().unwrap().requests()[0].id();
        let outcome = engine
            .dispatch(
                worker,
                command(64),
                origin(),
                ThreadCommand::AnswerRequest {
                    request,
                    answer: botd_domain::RequestAnswer::Choose {
                        option: "allow".into(),
                    },
                },
            )
            .await
            .unwrap();
        assert!(matches!(outcome, Outcome::Accepted { .. }));
        wait_until_on(engine, worker, "worker failed", |s| {
            s.thread().is_some_and(|t| {
                t.turns()
                    .iter()
                    .any(|turn| turn.phase() == TurnPhase::Failed)
            })
        })
        .await;
    } else {
        wait_until_on(engine, worker, "worker running", |s| {
            s.thread().is_some_and(|t| {
                t.turns()
                    .iter()
                    .any(|turn| turn.phase() == TurnPhase::Running)
            })
        })
        .await;
        engine
            .bot_command(
                ALICE,
                command(63),
                origin(),
                BotCommand::CancelTask { task },
            )
            .await
            .unwrap();
        wait_until_on(engine, worker, "worker stopped", |s| {
            s.thread().is_some_and(|t| {
                t.turns().iter().any(|turn| {
                    turn.outcome() == Some(&TurnOutcome::Interrupted) && turn.phase().is_settled()
                })
            })
        })
        .await;
    }
    worker
}

async fn export(engine: &Engine, host: &str, worker: ThreadId) {
    let log = engine.log_id();
    let events = engine.read(|r| r.events_after(None, 1000)).await.unwrap();
    assert!(events.len() < 1000);
    let mut starts = 0;
    for row in events {
        let payload = row.event.encode().unwrap();
        if payload["type"] == "worker_started" {
            starts += 1;
            assert_eq!(payload["thread"], json!(worker));
        }
        println!(
            "REPLAY {}",
            json!({
                "host":host, "log_id":log, "sequence":row.sequence,
                "stream":row.event.stream(), "version":row.version,
                "schema_version":botd_domain::EVENT_SCHEMA_VERSION, "payload":payload,
            })
        );
    }
    assert_eq!(starts, 1);
}
