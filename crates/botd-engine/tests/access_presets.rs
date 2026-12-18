//! A worker a bot starts from a preset: what it takes from the file, what it
//! is never given beyond its bot, and the steps the preset holds for the
//! person in it.

mod support;

use botd_domain::{PermissionMode, ThreadId};
use botd_engine::AgentTool;
use serde_json::json;
use support::configure::{config_dir, team};
use support::standing::{id_in, open_decisions, prompts, refused, running_worker, tool};
use support::team::{ALICE, working_task};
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
    assert_eq!(spec.ask_before, ["start_worker"]);
    let texts = prompts(&state);
    assert!(
        texts[0].starts_with("You review code.") && texts[0].ends_with("Review the diff."),
        "{texts:?}"
    );

    // A worker with no preset holds nothing of the kind.
    let plain = running_worker(&engine, alice, task).await;
    let plain = state_of(&engine, plain).await.thread().unwrap().spec();
    assert_eq!(plain.ask_before, Vec::<String>::new());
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
        ("missing", "no preset"),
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
    engine.shutdown().await;
}
