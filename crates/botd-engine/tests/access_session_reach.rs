//! A bot that reads, messages and stops plain sessions: what its `sessions`
//! key reaches, what waits for the person, and who the message is from.

mod support;

use botd_domain::ThreadId;
use botd_engine::{AgentTool, Engine, ToolError};
use serde_json::{Value, json};
use support::standing::{id_in, open_decisions, project, prompts, refused, running_worker, tool};
use support::team::{ALICE, BOB, answer, inbox, message_from, team, wait_entry, working_task};
use support::{state_of, wait_until_on};

#[test]
fn fake_harness() {
    support::fake_harness();
}

async fn open(engine: &Engine, bot: ThreadId, shop: &std::path::Path, prompt: &str) -> ThreadId {
    let call = json!({"project": shop.to_string_lossy(), "prompt": prompt});
    let started = tool(engine, bot, AgentTool::StartSession, call)
        .await
        .unwrap();
    id_in(&started, "thread")
}

async fn call(
    engine: &Engine,
    bot: ThreadId,
    which: AgentTool,
    session: ThreadId,
    extra: Value,
) -> Result<Value, ToolError> {
    let mut arguments = json!({"session": session});
    if let (Some(into), Some(from)) = (arguments.as_object_mut(), extra.as_object()) {
        into.extend(from.clone());
    }
    tool(engine, bot, which, arguments).await
}

const START: &str = "[access]\nsessions = \"start\"\n";
const MANAGE: &str = "[access]\nsessions = \"manage\"\n";

#[tokio::test(flavor = "multi_thread")]
async fn start_reaches_the_sessions_a_bot_opened_and_manage_reaches_every_one() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, carol]) = team(&env, dir.path(), [START, MANAGE, ""]).await;

    let mine = open(&engine, alice, &shop, "Look at the cart.").await;
    let bobs = open(&engine, bob, &shop, "Look at the till.").await;

    let read = call(&engine, alice, AgentTool::ReadSession, mine, json!({}))
        .await
        .unwrap();
    assert_eq!(read["result"], "read");
    assert_eq!(read["session"]["opened_by_you"], true);
    assert_eq!(read["session"]["title"], "Look at the cart.");
    assert!(
        read["messages"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("Look at the cart."),
        "{read}"
    );
    // Another bot's session is refused, naming the key, in the same words
    // as one that does not exist.
    let other = call(&engine, alice, AgentTool::ReadSession, bobs, json!({})).await;
    assert!(refused(&other, "manage"), "{other:?}");
    let nowhere = ThreadId::from_uuid(uuid::Uuid::now_v7());
    let missing = call(&engine, alice, AgentTool::ReadSession, nowhere, json!({})).await;
    assert!(refused(&missing, "manage"), "{missing:?}");
    for which in [AgentTool::MessageSession, AgentTool::StopSession] {
        let result = call(&engine, alice, which, bobs, json!({"text": "hi"})).await;
        assert!(refused(&result, "manage"), "{which:?} {result:?}");
    }

    // A bot that manages reads a session it did not open.
    let theirs = call(&engine, bob, AgentTool::ReadSession, mine, json!({}))
        .await
        .unwrap();
    assert_eq!(theirs["session"]["opened_by_you"], false);
    // A bot with no `sessions` reaches nothing, and the refusal names it.
    let none = call(&engine, carol, AgentTool::ReadSession, mine, json!({})).await;
    assert!(refused(&none, "sessions"), "{none:?}");
    engine.shutdown().await;
}

async fn add_foreign_history(engine: &Engine, mixed: ThreadId) {
    use botd_domain::{Address, DaemonName, ThreadCommand, UserMessage};

    // The session started locally. Only a later message carries foreign work.
    let remote = DaemonName::new("mac").unwrap();
    let origin = botd_store::testing::identity().daemon_origin(&[
        Address::new("ana", &remote).unwrap(),
        Address::new("reviewer", &remote).unwrap(),
    ]);
    let outcome = engine
        .dispatch(
            mixed,
            support::command(71),
            origin,
            ThreadCommand::SendMessage {
                turn: support::turn(71),
                item: support::item(71),
                message: UserMessage {
                    text: "private peer context".into(),
                    attachments: vec![],
                },
            },
        )
        .await
        .unwrap();
    assert!(matches!(outcome, botd_store::Outcome::Accepted { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn foreign_history_hides_a_plain_session_from_its_opener_and_managers() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [START, MANAGE, ""]).await;
    let local = open(&engine, alice, &shop, "Check the cart.").await;
    let mixed = open(&engine, alice, &shop, "Check the till.").await;

    add_foreign_history(&engine, mixed).await;

    let nowhere = ThreadId::from_uuid(uuid::Uuid::now_v7());
    for caller in [alice, bob] {
        for (which, extra) in [
            (AgentTool::ReadSession, json!({})),
            (AgentTool::MessageSession, json!({"text":"continue"})),
            (AgentTool::StopSession, json!({})),
        ] {
            let refusal = async |id: ThreadId| {
                let result = call(&engine, caller, which, id, extra.clone()).await;
                let Err(ToolError::Refused(why)) = result else {
                    panic!("expected a generic refusal, got {result:?}");
                };
                why.replace(&id.to_string(), "<session>")
            };
            assert_eq!(refusal(mixed).await, refusal(nowhere).await);
        }
        let read = call(&engine, caller, AgentTool::ReadSession, local, json!({}))
            .await
            .unwrap();
        assert_eq!(read["session"]["title"], "Check the cart.");
    }
    let listed = tool(&engine, bob, AgentTool::ListSessions, json!({}))
        .await
        .unwrap();
    let rows = listed["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{listed}");
    assert_eq!(rows[0]["id"], json!(local));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_is_not_a_plain_session_is_never_reached() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [MANAGE, MANAGE, ""]).await;
    let task = working_task(&engine, ALICE, "alice", 41).await;
    let worker = running_worker(&engine, alice, task).await;

    for (which, target) in [
        (AgentTool::ReadSession, bob),
        (AgentTool::StopSession, alice),
        (AgentTool::ReadSession, worker),
    ] {
        let result = call(&engine, bob, which, target, json!({})).await;
        assert!(refused(&result, "No plain session"), "{result:?}");
    }
    // A worker runs none of the three.
    let result = call(&engine, worker, AgentTool::ReadSession, bob, json!({})).await;
    assert!(matches!(result, Err(ToolError::Refused(_))), "{result:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_reaches_the_session_framed_as_from_the_bot_and_once() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [START, MANAGE, ""]).await;
    let session = open(&engine, alice, &shop, "Look at the cart.").await;

    let text = json!({"text": "Also check the Firefox build."});
    let sent = call(
        &engine,
        bob,
        AgentTool::MessageSession,
        session,
        text.clone(),
    )
    .await
    .unwrap();
    assert_eq!(sent, json!({"result": "queued"}));
    let again = call(&engine, bob, AgentTool::MessageSession, session, text).await;
    assert!(again.is_ok());
    let entry = wait_entry(&engine, session, "the message is queued", |e| {
        message_from(e, BOB)
    })
    .await;
    assert!(
        entry.text().starts_with("Message from bot `bob`")
            && entry.text().ends_with("Also check the Firefox build."),
        "{}",
        entry.text()
    );
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 1);

    // The record names the bot as the author, by a tool.
    let db = env.session();
    let origins = db.column(
        "SELECT origin->>'author' || ' ' || (origin->'via'->>'type') \
         || ' ' || (origin->'on_behalf_of')::text \
         FROM events WHERE type = 'inbox_queued' AND payload LIKE '%Message from bot%'",
    );
    assert_eq!(origins, ["bob@test tool [\"owen@test\"]"]);

    let empty = call(
        &engine,
        bob,
        AgentTool::MessageSession,
        session,
        json!({"text": " "}),
    )
    .await;
    assert!(matches!(empty, Err(ToolError::Invalid(_))), "{empty:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_session_has_nothing_running_and_a_stop_with_nothing_to_stop_is_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, ..]) = team(&env, dir.path(), [START, "", ""]).await;
    let session = open(&engine, alice, &shop, "Look at the cart.").await;

    let stopped = call(&engine, alice, AgentTool::StopSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(stopped, json!({"result": "stopped"}));
    support::wait_no_pending_effects(&engine).await;
    let state = state_of(&engine, session).await;
    assert!(state.thread().unwrap().in_flight_turn().is_none());
    let read = call(&engine, alice, AgentTool::ReadSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(read["session"]["state"], "idle");
    let again = call(&engine, alice, AgentTool::StopSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(again, json!({"result": "nothing_to_stop"}));
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_of_the_three_waits_for_the_person_and_is_done_when_approved() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\n\
                ask_before = [\"read_session\", \"message_session\", \"stop_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;

    let mut gates = Vec::new();
    for (n, (which, extra)) in [
        (AgentTool::ReadSession, json!({})),
        (AgentTool::MessageSession, json!({"text": "Hold on."})),
        (AgentTool::StopSession, json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        let waiting = call(&engine, alice, which, session, extra).await.unwrap();
        assert_eq!(waiting["result"], "waiting", "{waiting}");
        gates.push((n, id_in(&waiting, "decision")));
    }
    let open = open_decisions(&engine, alice).await;
    let names: Vec<_> = open
        .iter()
        .filter_map(|d| d.kind().gate().map(|g| g.tool.name()))
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(open.iter().any(|d| d.question().contains("Hold on.")));
    // Nothing was said into the session while the steps waited.
    assert_eq!(prompts(&state_of(&engine, session).await).len(), 1);

    for (n, decision) in gates {
        answer(&engine, alice, 80 + n as u128, decision, "approve").await;
    }
    support::wait_no_pending_effects(&engine).await;
    let state = wait_until_on(&engine, alice, "the thread read each answer", |s| {
        s.thread().is_some_and(|t| {
            t.inbox()
                .iter()
                .filter(|e| e.text().contains("Approved"))
                .count()
                >= 3
        })
    })
    .await;
    let said: Vec<String> = inbox(&state).iter().map(|e| e.text().to_owned()).collect();
    assert!(
        said.iter().any(|p| p.contains("Look at the till.")),
        "the read's answer reached the thread: {said:?}"
    );
    let theirs = inbox(&state_of(&engine, session).await);
    assert!(
        theirs.iter().any(|e| e.text().ends_with("Hold on.")),
        "{theirs:?}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_message_is_refused_when_the_session_was_archived_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\nask_before = [\"message_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;
    let waiting = call(
        &engine,
        alice,
        AgentTool::MessageSession,
        session,
        json!({"text": "Hold on."}),
    )
    .await
    .unwrap();
    let decision = id_in(&waiting, "decision");

    engine
        .dispatch(
            session,
            botd_domain::CommandId::from_uuid(uuid::Uuid::from_u128(0x5eed)),
            botd_store::testing::origin(),
            botd_domain::ThreadCommand::SetArchived { archived: true },
        )
        .await
        .unwrap();
    answer(&engine, alice, 90, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let entry = wait_entry(&engine, alice, "the refusal is read", |e| {
        e.text().contains("could not be done")
    })
    .await;
    assert!(entry.text().contains("archived"), "{}", entry.text());
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 0);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn approval_cannot_reopen_a_session_that_received_foreign_work() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\nask_before = [\"message_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;
    let waiting = call(
        &engine,
        alice,
        AgentTool::MessageSession,
        session,
        json!({"text": "Hold on."}),
    )
    .await
    .unwrap();
    let decision = id_in(&waiting, "decision");

    add_foreign_history(&engine, session).await;
    let before = refusals(&env);
    answer(&engine, alice, 90, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let entry = wait_entry(&engine, alice, "the refusal is read", |e| {
        e.text().contains("could not be done")
    })
    .await;
    assert!(
        entry.text().contains("No plain session"),
        "{}",
        entry.text()
    );
    assert!(!entry.text().contains("private peer context"));
    assert!(!entry.text().contains("Look at the till."));
    assert!(engine.flush_steps(std::time::Duration::from_secs(5)).await);
    assert_eq!(refusals(&env), before + 1);
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 0);
    engine.shutdown().await;
}

/// The count of access refusals the log holds.
fn refusals(env: &support::Env) -> usize {
    env.session()
        .scalar("SELECT count(*) FROM steps WHERE kind = 'bot.access_refused'")
        .parse()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_into_a_wider_session_waits_for_the_person_whatever_ask_before_says() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) =
        support::team::team_with(&env, dir.path(), [MANAGE, START, ""], |config| {
            config.declared[0].permission_mode = botd_domain::PermissionMode::ApprovalRequired;
            config.declared[1].permission_mode = botd_domain::PermissionMode::FullAccess;
        })
        .await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;
    let text = json!({"text": "Run the migration."});

    let waiting = call(&engine, alice, AgentTool::MessageSession, session, text)
        .await
        .unwrap();
    assert_eq!(waiting["result"], "waiting", "{waiting}");
    let held = open_decisions(&engine, alice).await;
    let question = held[0].question();
    assert!(
        question.contains("full_access") && question.contains("approval_required"),
        "{question}"
    );
    assert!(question.contains("Run the migration."), "{question}");
    // Reading is no work, so a read of the same session is not held.
    let read = call(&engine, alice, AgentTool::ReadSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(read["result"], "read");
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 0);

    answer(&engine, alice, 70, id_in(&waiting, "decision"), "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let said = wait_entry(&engine, session, "the approved message", |e| {
        e.text().ends_with("Run the migration.")
    })
    .await;
    assert!(
        said.text().starts_with("Message from bot `alice`"),
        "{}",
        said.text()
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_after_new_work_stops_again_and_one_without_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [START, MANAGE, ""]).await;
    let session = open(&engine, alice, &shop, "Look at the cart.").await;
    let halt = || call(&engine, alice, AgentTool::StopSession, session, json!({}));

    assert_eq!(halt().await.unwrap()["result"], "stopped");
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(halt().await.unwrap()["result"], "nothing_to_stop");

    // New work, in the same turn of the caller, is stopped again.
    let sent = call(
        &engine,
        bob,
        AgentTool::MessageSession,
        session,
        json!({"text": "One more thing."}),
    )
    .await
    .unwrap();
    assert_eq!(sent["result"], "queued");
    wait_until_on(&engine, session, "a turn runs on the message", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
    assert_eq!(halt().await.unwrap()["result"], "stopped");
    support::wait_no_pending_effects(&engine).await;
    let read = call(&engine, alice, AgentTool::ReadSession, session, json!({}))
        .await
        .unwrap();
    assert_eq!(read["session"]["state"], "idle");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_with_a_message_waiting_reads_as_queued() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [START, MANAGE, ""]).await;
    let session = open(&engine, alice, &shop, "Look at the cart.").await;
    call(
        &engine,
        bob,
        AgentTool::MessageSession,
        session,
        json!({"text": "Behind the turn."}),
    )
    .await
    .unwrap();
    // The turn that runs keeps the message waiting.
    let read = call(&engine, alice, AgentTool::ReadSession, session, json!({}))
        .await
        .unwrap();
    assert!(
        ["running", "queued"].contains(&read["session"]["state"].as_str().unwrap()),
        "{read}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_of_a_session_nobody_has_is_logged_like_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let (engine, [_, bob, _]) = team(&env, dir.path(), [START, MANAGE, ""]).await;
    let before = refusals(&env);
    let nowhere = ThreadId::from_uuid(uuid::Uuid::now_v7());
    let missing = call(&engine, bob, AgentTool::ReadSession, nowhere, json!({})).await;
    assert!(refused(&missing, "No plain session"), "{missing:?}");
    support::wait_no_pending_effects(&engine).await;
    // The effect queue and the activity writer drain independently.
    assert!(engine.flush_steps(std::time::Duration::from_secs(5)).await);
    assert_eq!(refusals(&env), before + 1);
    let row = env.session().scalar(
        "SELECT json_build_array(bot, thread, body->>'tool')::text
         FROM steps WHERE kind = 'bot.access_refused' ORDER BY id DESC LIMIT 1",
    );
    assert_eq!(
        serde_json::from_str::<Value>(&row).unwrap(),
        json!([BOB, bob, "read_session"])
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approved_call_is_refused_when_access_was_lowered_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\nask_before = [\"stop_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;
    let waiting = call(&engine, alice, AgentTool::StopSession, session, json!({}))
        .await
        .unwrap();
    let decision = id_in(&waiting, "decision");

    let lowered = "[access]\nsessions = \"start\"\nask_before = [\"stop_session\"]\n";
    let members = [
        support::team::member(dir.path(), "alice", ALICE, lowered),
        support::team::member(dir.path(), "bob", BOB, MANAGE),
        support::team::member(dir.path(), "carol", support::team::CAROL, ""),
    ];
    assert!(
        engine
            .set_bots(support::standing::declared(
                &members.iter().collect::<Vec<_>>()
            ))
            .await
            .is_empty()
    );
    answer(&engine, alice, 91, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let entry = wait_entry(&engine, alice, "the refusal is read", |e| {
        e.text().contains("could not be done")
    })
    .await;
    assert!(entry.text().contains("manage"), "{}", entry.text());
    let state = state_of(&engine, session).await;
    assert!(state.thread().unwrap().in_flight_turn().is_some());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_foreign_approval_cannot_release_a_local_tool_after_restart() {
    use botd_domain::{Address, DaemonName, DecisionAnswer, ThreadCommand};
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\nask_before = [\"message_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;
    let waiting = call(
        &engine,
        alice,
        AgentTool::MessageSession,
        session,
        json!({"text":"hold this message"}),
    )
    .await
    .unwrap();
    let decision = id_in(&waiting, "decision");
    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;
    let (engine, _) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let identity = botd_store::testing::identity();
    let peer = Address::new("ana", &DaemonName::new("mac").unwrap()).unwrap();
    let before = refusals(&env);
    let answer = ThreadCommand::AnswerDecision {
        decision,
        answer: DecisionAnswer::Choose {
            option: "approve".into(),
        },
    };
    let foreign = identity.daemon_origin(&[peer]);
    let bot = Address::new("alice", identity.daemon()).unwrap();
    for (id, origin) in [
        (
            97,
            identity.tool_origin(bot, std::slice::from_ref(identity.owner())),
        ),
        (
            98,
            identity.session_origin(std::slice::from_ref(identity.owner())),
        ),
        (99, foreign.clone()),
    ] {
        let outcome = engine
            .dispatch(alice, support::command(id), origin, answer.clone())
            .await;
        assert!(matches!(outcome, Err(botd_engine::EngineError::Refused(_))));
        assert_eq!(open_decisions(&engine, alice).await.len(), 1);
    }

    // Simulate an old writer recording a remote answer despite a local
    // release effect. Leave the append-only history untouched.
    let raw = serde_json::to_string(&foreign).unwrap();
    env.session().execute(&format!(
        "CREATE FUNCTION old_answer() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
            IF NEW.type = 'decision_answered' THEN NEW.origin := $json${raw}$json$::jsonb; END IF;
            RETURN NEW;
         END $$;
         CREATE TRIGGER old_writer BEFORE INSERT ON events FOR EACH ROW EXECUTE FUNCTION old_answer()"
    ));
    let outcome = engine
        .dispatch(
            alice,
            support::command(100),
            identity.local_origin(),
            answer,
        )
        .await
        .unwrap();
    assert!(matches!(outcome, botd_store::Outcome::Accepted { .. }));
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 0);
    assert!(engine.flush_steps(std::time::Duration::from_secs(5)).await);
    assert_eq!(refusals(&env), before + 4);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_message_cannot_use_the_bots_old_access_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let env = support::Env::new(dir.path());
    let shop = project(dir.path());
    let held = "[access]\nsessions = \"manage\"\nask_before = [\"message_session\"]\n";
    let (engine, [alice, bob, _]) = team(&env, dir.path(), [held, MANAGE, ""]).await;
    let session = open(&engine, bob, &shop, "Look at the till.").await;
    let waiting = call(
        &engine,
        alice,
        AgentTool::MessageSession,
        session,
        json!({"text": "Hold on."}),
    )
    .await
    .unwrap();
    let decision = id_in(&waiting, "decision");

    engine.shutdown().await;
    drop(engine);
    env.wait_ledger_free().await;
    let (engine, _) = team(&env, dir.path(), [START, MANAGE, ""]).await;
    let before = refusals(&env);
    answer(&engine, alice, 90, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let entry = wait_entry(&engine, alice, "refusal after restart", |e| {
        e.text().contains("could not be done")
    })
    .await;
    assert!(entry.text().contains("manage"), "{}", entry.text());
    assert_eq!(inbox(&state_of(&engine, session).await).len(), 0);
    assert!(engine.flush_steps(std::time::Duration::from_secs(5)).await);
    assert_eq!(refusals(&env), before + 1);
    engine.shutdown().await;
}
