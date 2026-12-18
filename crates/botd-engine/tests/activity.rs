//! What a turn leaves in the activity log, through a real store and the
//! fake harness as a real process.

mod support;

use botd_store::testing::origin;
use std::time::Duration;

use botd_domain::{
    ActivityAnswer as Answer, ActivityQuery as Query, BotId, BotName, CommandId, MemoryCall,
    MemoryQuery, Mind, ThreadCommand, ThreadId, TurnPhase,
};
use botd_engine::{
    ActivityError, ActivityViewer as Viewer, BotsConfig, Engine, EngineError, MemoryClient,
    MemoryDeadlines, MemoryTarget,
};
use botd_memory::fake::FakeMemoryServer;
use botd_store::Outcome;
use support::{
    Env, PATIENCE, Setup, THREAD, answer, command, create_thread, send, turn,
    wait_no_pending_effects, wait_phase,
};

#[test]
fn fake_harness() {
    support::fake_harness();
}

const SCRIPT: &str = "
started
say Looking at the folder.
command ls
done a.txt
usage 100 20
complete
";

/// Steps a command decides: they commit with it.
const WITH_A_COMMAND: &str = "kind IN ('turn', 'reply.received', 'tool.call', 'decision.raised', 'decision.answered', 'command.refused')";

/// Steps the engine queues for the writer.
const QUEUED: &str = "kind IN ('session.started', 'prompt.sent', 'model.wait', 'session.stopped')";

/// The kinds and phases of the steps `filter` picks, oldest first, once
/// everything recorded is written.
async fn kinds(engine: &Engine, env: &Env, filter: &str) -> Vec<String> {
    assert!(
        engine.flush_steps(PATIENCE).await,
        "the steps were not written"
    );
    env.session().column(&format!(
        "SELECT kind || ':' || phase FROM steps WHERE {filter} ORDER BY id"
    ))
}

async fn run_turn(env: &Env, script: &str, text: &str) -> Engine {
    let (engine, _) = env.start(script).await;
    create_thread(&engine).await;
    send(&engine, 0, text).await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;
    engine
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_leaves_its_steps_in_the_order_it_took_them() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let engine = run_turn(&env, SCRIPT, "list the files").await;
    engine.shutdown().await;

    assert_eq!(
        kinds(&engine, &env, WITH_A_COMMAND).await,
        [
            "turn:start",
            "reply.received:point",
            "tool.call:start",
            "tool.call:end",
            "turn:end",
        ]
    );
    // The model is waited on twice: for the first reply, and for what
    // follows the command.
    assert_eq!(
        kinds(&engine, &env, QUEUED).await,
        [
            "session.started:point",
            "prompt.sent:point",
            "model.wait:start",
            "model.wait:end",
            "model.wait:start",
            "model.wait:end",
            "session.stopped:point",
        ]
    );

    let db = env.session();
    let thread = THREAD.to_string();
    let scalar = |sql: &str| db.scalar(&sql.replace("THREAD", &thread));
    assert_eq!(
        scalar("SELECT body->'message'->>'text' FROM steps WHERE kind = 'prompt.sent'"),
        "list the files"
    );
    assert_eq!(
        scalar("SELECT body->>'text' FROM steps WHERE kind = 'reply.received'"),
        "Looking at the folder."
    );
    assert_eq!(
        scalar(
            "SELECT body->'input'->>'command' FROM steps WHERE kind = 'tool.call' AND phase = 'start'"
        ),
        "ls"
    );
    assert_eq!(
        scalar(
            "SELECT body->'output'->'result'->>'output' FROM steps WHERE kind = 'tool.call' AND phase = 'end'"
        ),
        "a.txt"
    );
    assert_eq!(
        scalar("SELECT summary FROM steps WHERE kind = 'tool.call' AND phase = 'end'"),
        "completed, exit 0"
    );
    // A session's thread is its session, and has no bot and no task.
    assert_eq!(
        scalar(
            "SELECT count(*) FROM steps WHERE thread IS DISTINCT FROM 'THREAD' OR session IS DISTINCT FROM 'THREAD' OR bot IS NOT NULL OR task IS NOT NULL"
        ),
        "0"
    );
    // Every step that happens inside a turn names it.
    assert_eq!(
        scalar(
            "SELECT count(*) FROM steps WHERE kind NOT IN ('session.started', 'session.stopped') AND turn IS NULL"
        ),
        "0"
    );
    // Each span has both its rows, and a duration.
    assert_eq!(scalar("SELECT count(*) FROM spans WHERE open"), "0");
    assert_eq!(
        db.column("SELECT kind FROM spans WHERE kind IN ('turn', 'tool.call') AND duration IS NOT NULL ORDER BY kind"),
        ["tool.call", "turn"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_is_raised_and_answered_as_one_span() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start("started\nask Run cargo test?\nsay ok\ncomplete\n")
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "test it").await;
    let state = wait_phase(&engine, turn(0), TurnPhase::WaitingOnUser).await;
    answer(&engine, 0, state.thread().unwrap().requests()[0].id()).await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;

    assert_eq!(
        kinds(
            &engine,
            &env,
            "kind IN ('decision.raised', 'decision.answered')"
        )
        .await,
        ["decision.raised:start", "decision.answered:end"]
    );
    let db = env.session();
    assert_eq!(
        db.column(
            "SELECT summary || ' / ' || open::text FROM spans WHERE kind = 'decision.raised'"
        ),
        ["approval wanted: Run cargo test? / false"]
    );
    assert_eq!(
        db.scalar("SELECT origin->'via'->>'type' FROM steps WHERE kind = 'decision.answered'"),
        "device"
    );
    // The model is not waited on while a person is.
    assert_eq!(
        db.column("SELECT body->>'ended_by' FROM steps WHERE kind = 'model.wait' AND phase = 'end' ORDER BY id"),
        ["request", "item"]
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_is_kept_out_of_every_step() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            secrets: vec!["hunter2-api-key".to_owned()],
            ..Setup::new(SCRIPT)
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "log in with hunter2-api-key now").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    engine.shutdown().await;

    let db = env.session();
    assert_eq!(
        db.scalar("SELECT summary FROM steps WHERE kind = 'prompt.sent'"),
        "log in with [redacted] now"
    );
    assert_eq!(
        db.scalar(
            "SELECT count(*) FROM steps WHERE summary || coalesce(body::text, '') LIKE '%hunter2%'"
        ),
        "0"
    );
}

/// What a harness prints, a command it runs and what the command prints
/// are the places a secret from the environment ends up.
const LEAKY: &str = "
started
say The key is hunter2-api-key, keep it safe.
command curl -H 'x-api-key: hunter2-api-key' https://example.test
done {\"echo\":\"hunter2-api-key\"}
complete
";

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_a_harness_prints_never_reaches_the_event_log() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env
        .start_setup(Setup {
            secrets: vec!["hunter2-api-key".to_owned()],
            ..Setup::new(LEAKY)
        })
        .await;
    create_thread(&engine).await;
    send(&engine, 0, "what is the key?").await;
    let state = wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    wait_no_pending_effects(&engine).await;
    engine.shutdown().await;

    let db = env.session();
    // The reply, the command and its output are in the log, with the key
    // replaced.
    assert_eq!(
        db.scalar("SELECT count(*) FROM events WHERE payload LIKE '%[redacted]%'"),
        "3"
    );
    assert_eq!(
        db.scalar("SELECT count(*) FROM events WHERE payload LIKE '%hunter2%'"),
        "0"
    );
    assert_eq!(
        db.scalar(
            "SELECT count(*) FROM steps WHERE summary || coalesce(body::text, '') LIKE '%hunter2%'"
        ),
        "0"
    );
    // What the actor holds and the read models hold, which the events
    // build, have none either.
    assert!(!format!("{state:?}").contains("hunter2"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_body_over_the_inline_limit_is_an_attachment() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let output = "x".repeat(1000);
    let (engine, _) = env
        .start(&format!(
            "started\ncommand cat big\ndone {output}\ncomplete\n"
        ))
        .await;
    engine.set_inline_limit(300);
    create_thread(&engine).await;
    send(&engine, 0, "print it").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    engine.shutdown().await;

    let db = env.session();
    assert_eq!(
        db.scalar(
            "SELECT (body IS NULL)::text FROM steps WHERE kind = 'tool.call' AND phase = 'end'"
        ),
        "true"
    );
    let hash =
        db.scalar("SELECT body_attachment FROM steps WHERE kind = 'tool.call' AND phase = 'end'");
    let hex = hash.strip_prefix("sha256:").expect(&hash);
    let stored = std::fs::read_to_string(env.root.join("attachments").join(hex)).unwrap();
    let body: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(body["output"]["result"]["output"], output);
    // The small bodies stayed in their rows.
    assert_eq!(
        db.scalar("SELECT count(*) FROM steps WHERE body_attachment IS NOT NULL"),
        "1"
    );
}

/// Opening the attachment folder removes the temporary files it finds, which
/// are what a crash leaves and also what a write in flight is. The log opens
/// it once, with the recorder, and a read or a prune that opened it again
/// would take a file from under a write that is finishing.
#[tokio::test(flavor = "multi_thread")]
async fn reading_and_pruning_the_log_leave_a_write_in_flight_alone() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let output = "x".repeat(1000);
    let (engine, _) = env
        .start(&format!(
            "started\ncommand cat big\ndone {output}\ncomplete\n"
        ))
        .await;
    engine.set_inline_limit(300);
    create_thread(&engine).await;
    send(&engine, 0, "print it").await;
    wait_phase(&engine, turn(0), TurnPhase::Completed).await;
    assert!(engine.flush_steps(PATIENCE).await);

    let inflight = env.root.join("attachments").join(".tmp-in-flight");
    std::fs::write(&inflight, "half a body").unwrap();
    let id = env
        .session()
        .scalar("SELECT id::text FROM steps WHERE kind = 'tool.call' AND phase = 'end'");
    let Answer::Row { row } = engine
        .read_activity(Viewer::Admin, Query::Show { id })
        .await
        .unwrap()
    else {
        panic!("not a row");
    };
    assert_eq!(row.body.unwrap()["output"]["result"]["output"], output);
    assert!(inflight.exists(), "a read removed a write in flight");
    engine
        .prune_activity(origin(), "1d".parse().unwrap())
        .await
        .unwrap();
    assert!(inflight.exists(), "a prune removed a write in flight");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_command_is_a_step_once_however_often_it_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;

    // The thread does not exist, so the domain refuses. The same command
    // again is answered from its receipt and records nothing more.
    for _ in 0..2 {
        let outcome = send(&engine, 0, "hello").await;
        assert!(matches!(outcome, Outcome::Rejected(_)), "{outcome:?}");
    }
    // A version 5 id is the engine's own, and is refused before the domain
    // sees it.
    let reserved = CommandId::from_uuid(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, b"mine"));
    let refused = engine
        .dispatch(
            THREAD,
            reserved,
            origin(),
            ThreadCommand::SetArchived { archived: true },
        )
        .await;
    assert!(matches!(refused, Err(EngineError::ReservedCommandId(_))));
    // An id used on another thread is taken.
    create_thread(&engine).await;
    let other = ThreadId::from_u128(0x8);
    let taken = engine
        .dispatch(
            other,
            command(0),
            origin(),
            ThreadCommand::Create {
                spec: botd_domain::ThreadSpec {
                    project: support::PROJECT,
                    title: "other".to_owned(),
                    profile: botd_domain::ProfileId(support::HARNESS.to_owned()),
                    model: botd_domain::ModelSelection {
                        model: botd_domain::ModelId("fake-model".to_owned()),
                        options: std::collections::BTreeMap::default(),
                    },
                    permission_mode: botd_domain::PermissionMode::ApprovalRequired,
                    tools: botd_domain::Tools::all(),
                    origin: botd_domain::ThreadOrigin::Session,
                    ..botd_domain::ThreadSpec::for_test()
                },
            },
        )
        .await;
    assert!(matches!(taken, Err(EngineError::CommandIdTaken { .. })));

    assert_eq!(
        kinds(&engine, &env, "kind = 'command.refused'").await,
        ["command.refused:point"; 3]
    );
    let db = env.session();
    assert_eq!(
        db.column("SELECT coalesce(body->>'reason', body->'rejection'->>'type') FROM steps WHERE kind = 'command.refused' ORDER BY id"),
        ["not_created", "reserved_command_id", "command_id_taken"]
    );
    assert_eq!(
        db.scalar("SELECT body->'command'->>'type' FROM steps WHERE kind = 'command.refused' ORDER BY id LIMIT 1"),
        "send_message"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_memory_call_is_a_span_for_the_bot() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let socket = dir.path().join("memory.sock");
    let fake = FakeMemoryServer::start(&socket, &["list", "read"]);
    fake.insert(
        "scout",
        "fact",
        "Owen keeps the seed list in the shared drive.",
    );
    let client = MemoryClient::new(
        MemoryTarget::Socket(socket),
        MemoryDeadlines {
            call: Duration::from_secs(5),
            bulk: Duration::from_secs(5),
        },
    )
    .unwrap();
    let (engine, _) = env
        .start_setup(Setup {
            memory: Some(client),
            ..Setup::new(SCRIPT)
        })
        .await;
    // The step names the bot by its id, once the bot is declared.
    let scout = BotName::new("scout").unwrap();
    let bot = support::bot(dir.path(), "scout", BotId::from_u128(0x5c), None);
    assert!(
        engine
            .set_bots(BotsConfig {
                declared: vec![bot],
                ..BotsConfig::default()
            })
            .await
            .is_empty()
    );
    engine
        .curate_memory(
            origin(),
            &scout,
            Mind::Bot,
            MemoryCall::List(MemoryQuery::default()),
        )
        .await
        .unwrap();

    assert_eq!(
        kinds(&engine, &env, "kind LIKE 'memory.%'").await,
        ["memory.curate:start", "memory.curate:end"]
    );
    let db = env.session();
    assert_eq!(
        db.column("SELECT bot || ' ' || open::text || ' ' || (start_body->'input'->>'call') FROM spans WHERE kind = 'memory.curate'"),
        [format!("{} false list", BotId::from_u128(0x5c))]
    );
    engine.shutdown().await;
}

/// An agent that fills its reader with slow questions does not make the
/// user wait: the two have readers of their own.
#[tokio::test(flavor = "multi_thread")]
async fn an_agents_slow_questions_do_not_hold_up_the_user() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let (engine, _) = env.start(SCRIPT).await;
    let slow = Query::Sql {
        statement: "select pg_sleep(3)".to_owned(),
        limit: None,
    };
    let agent = Viewer::Session(THREAD);
    let asking: Vec<_> = (0..3)
        .map(|_| {
            let (engine, slow, agent) = (engine.clone(), slow.clone(), agent.clone());
            tokio::spawn(async move { engine.read_activity(agent, slow).await })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = std::time::Instant::now();
    let answer = engine
        .read_activity(
            Viewer::Admin,
            Query::Sql {
                statement: "select 1".to_owned(),
                limit: None,
            },
        )
        .await
        .expect("the user's question");
    let waited = started.elapsed();
    assert!(matches!(answer, Answer::Sql { .. }), "{answer:?}");
    assert!(
        waited < Duration::from_secs(2),
        "the user waited {waited:?} behind the agents"
    );
    for question in asking {
        question.abort();
    }
}

/// Agent connections that all ask slow questions at once do not fill the
/// runtime's blocking threads: the questions wait for their turn without a
/// thread, and the ones past the line are refused at once. The user's
/// question, which needs a thread, is answered at once. The runtime here has
/// four blocking threads, so twenty questions that each held one would leave
/// the user's waiting for all of them.
#[test]
fn many_slow_agent_questions_leave_a_blocking_thread_for_the_user() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let env = Env::new(dir.path());
        let (engine, _) = env.start(SCRIPT).await;
        let slow = Query::Sql {
            statement: "select pg_sleep(0.3)".to_owned(),
            limit: None,
        };
        let asking: Vec<_> = (0..20)
            .map(|_| {
                let (engine, slow) = (engine.clone(), slow.clone());
                tokio::spawn(
                    async move { engine.read_activity(Viewer::Session(THREAD), slow).await },
                )
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(150)).await;
        let started = std::time::Instant::now();
        engine
            .read_activity(
                Viewer::Admin,
                Query::Sql {
                    statement: "select 1".to_owned(),
                    limit: None,
                },
            )
            .await
            .expect("the user's question");
        let waited = started.elapsed();
        assert!(
            waited < Duration::from_millis(250),
            "the user waited {waited:?} behind the agents"
        );

        let (mut answered, mut refused) = (0, 0);
        for question in asking {
            match question.await.unwrap() {
                Ok(_) => answered += 1,
                Err(ActivityError::Unavailable(why)) if why.contains("too many") => refused += 1,
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(
            (answered, refused),
            (8, 12),
            "a line of eight, and the rest refused"
        );
        engine.shutdown().await;
    });
}
