//! A worker a bot starts from a preset: what it takes from the file, what it
//! is never given beyond its bot, and the steps the preset holds for the
//! person in it.

mod support;

use botd_domain::{GatedTool, PermissionMode, ThreadId};
use botd_engine::AgentTool;
use serde_json::json;
use support::configure::{config_dir, team};
use support::standing::{id_in, open_decisions, prompts, refused, running_worker, tool};
use support::team::{ALICE, answer, working_task};
use support::{Env, state_of, wait_until_on};

#[test]
fn fake_harness() {
    support::fake_harness();
}

fn preset(root: &std::path::Path, name: &str, text: &str) {
    let dir = config_dir(root).join("presets");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.toml")), text).unwrap();
}

const REVIEWER: &str = "instructions = \"You review code.\"\n\
                        permission_mode = \"approval_required\"\n\
                        tools = [\"read\"]\n\
                        ask_before = [\"start_worker\"]\n";

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_started_from_a_preset_takes_its_mode_tools_and_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    preset(dir.path(), "reviewer", REVIEWER);
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 50).await;

    let started = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Review the diff.", "task": task, "preset": "reviewer"}),
    )
    .await
    .unwrap();
    let worker: ThreadId = id_in(&started, "thread");
    let state = wait_until_on(&engine, worker, "the worker's first turn", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
    let spec = state.thread().unwrap().spec();
    assert_eq!(spec.permission_mode, PermissionMode::ApprovalRequired);
    assert_eq!(spec.tools.iter().count(), 1);
    assert_eq!(spec.ask_before, [GatedTool::StartWorker]);
    let texts = prompts(&state);
    assert!(
        texts[0].starts_with("You review code.") && texts[0].ends_with("Review the diff."),
        "{texts:?}"
    );

    // A worker with no preset holds nothing of the kind.
    let plain = running_worker(&engine, alice, task).await;
    let plain = state_of(&engine, plain).await.thread().unwrap().spec();
    assert_eq!(plain.ask_before, Vec::<GatedTool>::new());
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_step_a_preset_holds_waits_for_the_person_in_that_worker() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    preset(dir.path(), "reviewer", REVIEWER);
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 51).await;
    let started = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Review the diff.", "task": task, "preset": "reviewer"}),
    )
    .await
    .unwrap();
    let worker: ThreadId = id_in(&started, "thread");
    wait_until_on(&engine, worker, "the worker's turn", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;

    // The worker's own start of another worker waits, and its bot's does not.
    let held = tool(
        &engine,
        worker,
        AgentTool::StartWorker,
        json!({"prompt": "Look at one file."}),
    )
    .await
    .unwrap();
    assert_eq!(held["waiting"], true, "{held}");
    let open = open_decisions(&engine, worker).await;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(
        open[0].kind().gate().map(|g| g.tool.name()),
        Some("start_worker")
    );
    let free = running_worker(&engine, alice, task).await;
    assert_eq!(open_decisions(&engine, free).await.len(), 0);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preset_never_gives_a_worker_more_than_its_bot_or_what_botd_cannot_give() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    preset(
        dir.path(),
        "wide",
        "instructions = \"x\"\npermission_mode = \"full_access\"\n",
    );
    preset(dir.path(), "planner", "instructions = \"x\"\nplan = true\n");
    preset(
        dir.path(),
        "tree",
        "instructions = \"x\"\nrun_in = \"worktree\"\n",
    );
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 52).await;

    for (name, saying) in [
        ("wide", "wider"),
        ("planner", "plan mode"),
        ("tree", "worktree"),
    ] {
        let result = tool(
            &engine,
            alice,
            AgentTool::StartWorker,
            json!({"prompt": "Go.", "task": task, "preset": name}),
        )
        .await;
        assert!(refused(&result, saying), "{name}: {result:?}");
    }
    // A name with no file is a wrong argument, not a refusal of access.
    let result = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Go.", "task": task, "preset": "missing"}),
    )
    .await;
    assert!(
        matches!(&result, Err(botd_engine::ToolError::Invalid(why)) if why.contains("no preset")),
        "{result:?}"
    );
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_for_a_preset_worker_names_what_runs_and_a_changed_preset_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    preset(dir.path(), "reviewer", REVIEWER);
    let table = "[access]\nask_before = [\"start_worker\"]\n";
    let (engine, [alice, ..]) = team(&env, dir.path(), [table, "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 53).await;

    let waiting = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Review the diff.", "task": task, "preset": "reviewer"}),
    )
    .await
    .unwrap();
    assert_eq!(waiting["waiting"], true, "{waiting}");
    let open = open_decisions(&engine, alice).await;
    let question = open[0].question();
    for named in [
        "reviewer",
        "Permission mode: approval_required",
        "Tools: read",
        "Runs on:",
        "start_worker",
        "You review code.",
    ] {
        assert!(question.contains(named), "`{named}` is not in:\n{question}");
    }

    // The preset is edited before the person says yes: what would run is not
    // what was shown, so nothing runs.
    preset(
        dir.path(),
        "reviewer",
        "instructions = \"You rewrite everything.\"\ntools = [\"read\"]\n",
    );
    answer(&engine, alice, 80, id_in(&waiting, "decision"), "approve").await;
    support::wait_no_pending_effects(&engine).await;
    let workers = support::standing::bot_state(&engine, ALICE)
        .await
        .bot()
        .and_then(|b| b.task(task))
        .map(|t| t.workers().len())
        .unwrap();
    assert_eq!(workers, 0, "a changed preset starts no worker");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_a_preset_worker_starts_with_no_preset_holds_what_its_parent_holds() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    preset(
        dir.path(),
        "careful",
        "instructions = \"x\"\nask_before = [\"message_bot\"]\n",
    );
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 54).await;
    let started = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Go.", "task": task, "preset": "careful"}),
    )
    .await
    .unwrap();
    let parent: ThreadId = id_in(&started, "thread");
    wait_until_on(&engine, parent, "the worker's turn", |s| {
        s.thread().is_some_and(|t| t.in_flight_turn().is_some())
    })
    .await;
    let child = tool(
        &engine,
        parent,
        AgentTool::StartWorker,
        json!({"prompt": "Go on."}),
    )
    .await
    .unwrap();
    let child: ThreadId = id_in(&child, "thread");
    let held = wait_until_on(&engine, child, "the child's thread", |s| {
        s.thread().is_some()
    })
    .await
    .thread()
    .unwrap()
    .spec()
    .ask_before;
    assert!(held.contains(&GatedTool::MessageBot), "{held:?}");
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preset_that_names_no_mode_takes_the_default_and_never_more_than_its_bot() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    preset(dir.path(), "bare", "instructions = \"x\"\n");
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 55).await;
    let started = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Go.", "task": task, "preset": "bare"}),
    )
    .await
    .unwrap();
    let worker: ThreadId = id_in(&started, "thread");
    let mine = state_of(&engine, alice).await.thread().unwrap().spec();
    let theirs = wait_until_on(&engine, worker, "the worker's thread", |s| {
        s.thread().is_some()
    })
    .await
    .thread()
    .unwrap()
    .spec();
    assert_eq!(theirs.permission_mode, mine.permission_mode);
    engine.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_preset_that_runs_on_another_model_waits_for_the_person_even_when_nothing_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let env = Env::new(dir.path());
    preset(
        dir.path(),
        "cheap",
        "instructions = \"x\"\nmodel = \"fake/small\"\n",
    );
    let (engine, [alice, ..]) = team(&env, dir.path(), ["", "", ""]).await;
    let task = working_task(&engine, ALICE, "alice", 56).await;
    let waiting = tool(
        &engine,
        alice,
        AgentTool::StartWorker,
        json!({"prompt": "Go.", "task": task, "preset": "cheap"}),
    )
    .await
    .unwrap();
    assert_eq!(waiting["waiting"], true, "{waiting}");
    let open = open_decisions(&engine, alice).await;
    let question = open[0].question();
    assert!(
        question.contains("fake/small") && question.contains("not your profile and model"),
        "{question}"
    );
    engine.shutdown().await;
}
