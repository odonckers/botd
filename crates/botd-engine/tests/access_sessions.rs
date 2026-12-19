//! A bot that opens plain sessions on a project: what its `sessions` key
//! allows, what the session is, and what waits for the person first.

mod support;

use botd_config::BotDocument;
use botd_config::value::{AskStep, Sessions};
use botd_domain::ThreadId;
use botd_engine::{AgentTool, Engine, ToolError};
use serde_json::{Value, json};
use support::configure::{bot, configure, set};
use support::standing::{id_in, open_decisions, prompts, refused, running_worker, tool};
use support::team::{ALICE, answer, team, team_making, working_task};
use support::{Env, state_of, wait_until_on};

#[test]
fn fake_harness() {
    support::fake_harness();
}

fn start(project: &std::path::Path, prompt: &str) -> Value {
    json!({"project": project.to_string_lossy(), "prompt": prompt})
}

async fn ask(engine: &Engine, thread: ThreadId, call: Value) -> Result<Value, ToolError> {
    tool(engine, thread, AgentTool::StartSession, call).await
}

async fn list(engine: &Engine, thread: ThreadId) -> Result<Value, ToolError> {
    tool(engine, thread, AgentTool::ListSessions, json!({})).await
}

fn started(outcome: Result<Value, ToolError>) -> ThreadId {
    match outcome {
        Ok(answer) if answer["result"] == "started" => id_in(&answer, "thread"),
        other => panic!("a started session, got {other:?}"),
    }
}

fn project(dir: &std::path::Path) -> std::path::PathBuf {
    let project = dir.join("shop");
    std::fs::create_dir_all(&project).unwrap();
    project
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_with_sessions_opens_a_plain_session_that_says_who_opened_it() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nsessions = \"start\"\n", "", ""],
    )
    .await;

    let call = start(&shop, "Fix the checkout test.");
    let session = started(ask(&engine, alice, call.clone()).await);
    let state = wait_until_on(&engine, session, "the session's turn", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
    let texts = prompts(&state);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(
        texts[0].starts_with("The bot `alice` opened this session")
            && texts[0].ends_with("Fix the checkout test."),
        "{}",
        texts[0]
    );

    // The session is the bot's equal in nothing: no wider a mode, and it is
    // a plain session with no bot.
    let mine = state_of(&engine, alice).await.thread().unwrap().spec();
    let spec = state.thread().unwrap().spec();
    assert_eq!(spec.permission_mode, mine.permission_mode);
    assert_eq!(spec.profile, mine.profile);

    // The same call in the same turn opens the one session.
    assert_eq!(started(ask(&engine, alice, call).await), session);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_without_sessions_is_refused_and_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) = team(
        &env,
        dir.path(),
        ["", "[access]\nsessions = \"none\"\n", ""],
    )
    .await;

    for bot in [alice, bob] {
        let result = ask(&engine, bot, start(&shop, "Go.")).await;
        assert!(refused(&result, "sessions"), "{result:?}");
    }
    support::wait_no_pending_effects(&engine).await;
    let listed = list(&engine, alice).await;
    assert!(matches!(listed, Err(ToolError::Refused(_))), "{listed:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn listing_sessions_takes_manage_and_start_is_not_enough() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, bob, _]) = team(
        &env,
        dir.path(),
        [
            "[access]\nsessions = \"start\"\n",
            "[access]\nsessions = \"manage\"\n",
            "",
        ],
    )
    .await;

    let session = started(ask(&engine, alice, start(&shop, "Look around.")).await);
    let result = list(&engine, alice).await;
    assert!(refused(&result, "manage"), "{result:?}");
    let listed = list(&engine, bob).await.expect("bob lists sessions");
    let row = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == json!(session))
        .expect("the session is listed");
    assert!(row["project"].as_str().unwrap().ends_with("shop"), "{row}");
    let opened = state_of(&engine, session)
        .await
        .thread()
        .unwrap()
        .opened_by();
    assert!(
        opened.is_some(),
        "the session records the bot that opened it"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_needs_a_prompt_and_a_project_that_is_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nsessions = \"start\"\n", "", ""],
    )
    .await;

    let missing = ask(&engine, alice, start(&dir.path().join("nowhere"), "Go.")).await;
    assert!(
        matches!(missing, Err(ToolError::ProjectNotFound(_))),
        "{missing:?}"
    );
    let empty = ask(&engine, alice, start(&shop, "")).await;
    assert!(matches!(empty, Err(ToolError::Invalid(_))), "{empty:?}");
    // A new line in a field, or a way up out of the folder, is refused
    // before anything waits or opens.
    let lines = ask(&engine, alice, start(&shop, "Go.\u{1b}[31m")).await;
    assert!(matches!(lines, Err(ToolError::Invalid(_))), "{lines:?}");
    let up = shop.join("..").join("shop");
    let dots = ask(&engine, alice, start(&up, "Go.")).await;
    assert!(
        matches!(
            dots,
            Err(ToolError::Invalid(_) | ToolError::ProjectNotFound(_))
        ),
        "{dots:?}"
    );
    assert_eq!(open_decisions(&engine, alice).await, []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_opens_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nsessions = \"manage\"\n", "", ""],
    )
    .await;

    let task = working_task(&engine, ALICE, "alice", 40).await;
    let worker = running_worker(&engine, alice, task).await;
    let result = engine
        .call_tool(worker, AgentTool::StartSession, Some(start(&shop, "Go.")))
        .await;
    assert!(matches!(result, Err(ToolError::Refused(_))), "{result:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_session_waits_for_the_person_and_opens_once_when_approved() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let table = "[access]\nsessions = \"manage\"\nask_before = [\"start_session\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;

    let waiting = ask(&engine, alice, start(&shop, "Fix the checkout test."))
        .await
        .unwrap();
    assert_eq!(waiting["result"], "waiting");
    let decision = id_in(&waiting, "decision");
    let open = open_decisions(&engine, alice).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        open[0].kind().gate().map(|g| g.tool.name()),
        Some("start_session")
    );
    assert!(
        open[0].question().contains("Fix the checkout test.")
            && open[0].question().contains("shop"),
        "{}",
        open[0].question()
    );
    let before = sessions_of(&engine, alice).await;
    assert_eq!(before, []);

    answer(&engine, alice, 70, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let after = sessions_of(&engine, alice).await;
    assert_eq!(after.len(), 1, "{after:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denied_session_never_opens() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let table = "[access]\nsessions = \"manage\"\nask_before = [\"start_session\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;

    let waiting = ask(&engine, alice, start(&shop, "Go.")).await.unwrap();
    assert_eq!(waiting["result"], "waiting");
    let decision = id_in(&waiting, "decision");
    answer(&engine, alice, 71, decision, "deny").await;
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(sessions_of(&engine, alice).await, []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_wide_hold_applies_to_a_bot_that_names_none() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, ..]) = support::team::team_with(
        &env,
        dir.path(),
        ["[access]\nsessions = \"start\"\n", "", ""],
        |config| config.held = vec![AskStep::StartSession],
    )
    .await;
    let waiting = ask(&engine, alice, start(&shop, "Go.")).await;
    assert_eq!(waiting.unwrap()["result"], "waiting");
    engine.shutdown().await;
}

/// The ids of the plain sessions `bot` may list, for a bot that manages.
async fn sessions_of(engine: &Engine, bot: ThreadId) -> Vec<ThreadId> {
    let listed = list(engine, bot).await.expect("a list");
    listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| id_in(s, "id"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_bot_opens_no_sessions_whatever_its_maker_may() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let maker = "[access]\ncreate_bots = \"yes\"\nsessions = \"manage\"\n";
    let (engine, [alice, ..], made) = team_making(&env, dir.path(), [maker, "", ""]).await;

    tool(
        &engine,
        alice,
        AgentTool::CreateBot,
        json!({"name": "plain", "instructions": "x"}),
    )
    .await
    .unwrap();
    let path = made.join("plain.toml");
    let text = std::fs::read_to_string(&path).unwrap();
    let parsed = BotDocument::parse(&path, &text).unwrap();
    assert_eq!(parsed.access.sessions, Sessions::None);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_never_gives_a_bot_more_sessions_than_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\nconfigure = [\"bob\"]\nsessions = \"start\"\n";
    let (engine, [alice, ..]) = support::configure::team(&env, dir.path(), [table, "", ""]).await;

    let wider = configure(
        &engine,
        alice,
        set(&bot("bob"), "access.sessions", "manage"),
    )
    .await;
    assert!(matches!(wider, Err(ToolError::Refused(_))), "{wider:?}");
    assert_eq!(open_decisions(&engine, alice).await.len(), 0);
    // As wide as its own is a change a person approves, like any access.
    let same = configure(&engine, alice, set(&bot("bob"), "access.sessions", "start")).await;
    assert_eq!(same.unwrap()["result"], "waiting");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_has_at_most_three_open_sessions_and_a_held_one_counts_when_it_opens() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let (engine, [alice, ..]) = team(
        &env,
        dir.path(),
        ["[access]\nsessions = \"manage\"\n", "", ""],
    )
    .await;

    for n in 0..3 {
        let prompt = format!("Look at part {n}.");
        started(ask(&engine, alice, start(&shop, &prompt)).await);
    }
    let fourth = ask(&engine, alice, start(&shop, "One more.")).await;
    assert!(refused(&fourth, "3 sessions"), "{fourth:?}");
    assert_eq!(open_decisions(&engine, alice).await, []);
    assert_eq!(sessions_of(&engine, alice).await.len(), 3);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn listing_sessions_is_not_held_by_start_session() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let table = "[access]\nsessions = \"manage\"\nask_before = [\"start_session\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;

    let listed = list(&engine, alice).await.expect("a list, not a hold");
    assert_eq!(listed["sessions"], json!([]));
    assert_eq!(open_decisions(&engine, alice).await, []);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_approval_shows_the_resolved_folder_and_a_folder_that_resolves_elsewhere_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    let shop = project(dir.path());
    let other = dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&shop, &link).unwrap();
    let table = "[access]\nsessions = \"manage\"\nask_before = [\"start_session\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;

    let waiting = ask(&engine, alice, start(&link, "Go.")).await.unwrap();
    let decision = id_in(&waiting, "decision");
    let open = open_decisions(&engine, alice).await;
    let resolved = shop.canonicalize().unwrap();
    assert!(
        open[0].question().contains(&*resolved.to_string_lossy()),
        "{}",
        open[0].question()
    );

    // The approved folder is replaced by a link to another by the time the
    // person says yes: it resolves elsewhere, so nothing opens.
    std::fs::rename(&shop, dir.path().join("shop-moved")).unwrap();
    std::os::unix::fs::symlink(&other, &shop).unwrap();
    answer(&engine, alice, 72, decision, "approve").await;
    support::wait_no_pending_effects(&engine).await;
    assert_eq!(sessions_of(&engine, alice).await, []);
    engine.shutdown().await;
}
