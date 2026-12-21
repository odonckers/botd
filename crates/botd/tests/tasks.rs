//! `botd run`, `botd tasks` and `botd task` against a real server whose fake
//! harness holds each turn open. The test plays the agent: it reads the
//! token the fake logged for the bot's thread and calls the tool endpoint
//! with it, as the bot would.

use std::io::{BufRead as _, BufReader};

use botd_client::domain::TaskId;
use held::{PATIENCE, run, serve, stop, text, until};
use serde_json::{Value, json};
use support::Home;

#[path = "support/held.rs"]
mod held;
mod support;

#[test]
fn fake_harness() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

/// A task handed over from the command line is listed with what the bot
/// reports, reads back in full, and ends when it is cancelled.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_handed_over_listed_read_and_cancelled_from_the_command_line() {
    let home = Home::new();
    let served = serve(&home).await;

    let output = home.bot(&["run", "Add", "a", "flag.", "Keep", "it", "small."]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    assert!(err.contains("chief took the task"), "{err}");
    let task: TaskId = out.trim().parse().unwrap();
    let prefix = task.to_string()[..8].to_owned();

    let agent = home.agent();
    let listed = until(&home, &["tasks"], "working");
    assert!(
        listed.contains(&prefix)
            && listed.contains("chief")
            && listed.contains("Add a flag. Keep it small."),
        "{listed}"
    );
    agent.report(task, "status", "Reading the code.");
    let listed = until(&home, &["tasks"], "- Reading the code.");
    assert_eq!(listed.lines().count(), 1, "{listed}");

    let shown = home.bot(&["task", &prefix]);
    let (out, err) = text(&shown);
    assert!(shown.status.success(), "{err}");
    for wanted in [
        &task.to_string(),
        "working  chief",
        "doing    Reading the code.",
        "brief",
        "  Add a flag. Keep it small.",
        "journal",
        "  Reading the code.",
    ] {
        assert!(out.contains(wanted), "{wanted:?} is not in\n{out}");
    }
    let json: Value =
        serde_json::from_slice(&home.bot(&["task", &prefix, "--json"]).stdout).unwrap();
    assert_eq!(json["summary"]["id"], task.to_string());
    assert_eq!(json["journal"][0]["line"], "Reading the code.");

    let cancelled = home.bot(&["task", &prefix, "--cancel"]);
    assert!(cancelled.status.success(), "{}", text(&cancelled).1);
    until(&home, &["tasks", "--all"], "cancelled");
    let (open, err) = text(&home.bot(&["tasks"]));
    assert_eq!(open, "", "a cancelled task is not open");
    assert!(err.contains("no tasks"), "{err}");
    let (out, _) = text(&home.bot(&["task", &prefix]));
    assert!(out.contains("outcome  cancelled"), "{out}");
    let again = home.bot(&["task", &prefix, "--cancel"]);
    assert!(again.status.success(), "cancelling twice is not a fault");

    let (_, err) = text(&home.bot(&["task", "ffffffff"]));
    assert!(err.contains("no task has the id ffffffff"), "{err}");
    let json: Value =
        serde_json::from_slice(&home.bot(&["tasks", "--all", "--json"]).stdout).unwrap();
    assert_eq!(json[0]["phase"], "cancelled");
    stop(served).await;
}

/// A subtask is listed under its parent and a worker under the thread that
/// started it.
#[tokio::test(flavor = "multi_thread")]
async fn subtasks_and_workers_are_shown_under_what_started_them() {
    let home = Home::new();
    let served = serve(&home).await;
    let task = run(&home, &["Build", "it."]);
    let agent = home.agent();
    until(&home, &["tasks"], "working");

    let subtask = agent.call(
        "create_subtask",
        &json!({"parent": task, "title": "The first part", "brief": "A part."}),
    );
    agent.call(
        "start_worker",
        &json!({"task": task, "prompt": "Edit the parser."}),
    );
    let listed = until(&home, &["tasks"], "The first part");
    let lines: Vec<&str> = listed.lines().collect();
    assert_eq!(lines.len(), 2, "{listed}");
    assert!(lines[0].contains("Build it."), "{listed}");
    assert!(
        lines[1].starts_with("  ") && lines[1].contains("The first part"),
        "{listed}"
    );
    let shown = until(&home, &["task", &task.to_string()], "Edit the parser.");
    assert!(
        shown.contains(&format!(
            "subtasks\n  {}",
            &subtask["task"].as_str().unwrap()[..8]
        )),
        "{shown}"
    );
    stop(served).await;
}

/// Ids a bot makes together start alike, so the list shows more digits of them,
/// and what it shows names the task.
#[tokio::test(flavor = "multi_thread")]
async fn tasks_made_together_are_shown_with_enough_digits_to_name_each() {
    let home = Home::new();
    let served = serve(&home).await;
    let task = run(&home, &["Build", "it."]);
    let agent = home.agent();
    until(&home, &["tasks"], "working");

    let made: Vec<(Value, &str)> = ["The first part", "The second part"]
        .into_iter()
        .map(|title| {
            let made = agent.call(
                "create_subtask",
                &json!({"parent": task, "title": title, "brief": "A part."}),
            );
            (made, title)
        })
        .collect();
    let listed = until(&home, &["tasks"], "The second part");
    let lines: Vec<&str> = listed.lines().skip(1).collect();
    assert_eq!(lines.len(), 2, "{listed}");
    for ((made, title), line) in made.iter().zip(lines) {
        assert!(line.contains(title), "{listed}");
        let shown = line.split_whitespace().next().unwrap();
        assert!(
            made["task"]
                .as_str()
                .unwrap()
                .replace('-', "")
                .starts_with(shown)
        );
        let one = home.bot(&["task", shown]);
        assert!(
            String::from_utf8_lossy(&one.stdout).contains(title),
            "{shown}"
        );
    }
    stop(served).await;
}

/// `--wait` prints what the bot reports and ends by how the task ended.
#[tokio::test(flavor = "multi_thread")]
async fn waiting_prints_what_the_bot_reports_and_ends_by_the_outcome() {
    let home = Home::new();
    let served = serve(&home).await;

    let mut done = home.spawn(&["run", "--wait", "Finish", "this."]);
    let mut lines = BufReader::new(done.stdout.take().unwrap()).lines();
    let task: TaskId = lines.next().unwrap().unwrap().parse().unwrap();
    let agent = home.agent();
    agent.report(task, "status", "Reading the code.");
    agent.report(task, "done", "Finished it.");
    let rest: Vec<String> = lines.map(Result::unwrap).collect();
    assert_eq!(rest, ["Reading the code.", "Finished it."]);
    assert!(done.wait().unwrap().success());

    // The bot's thread is busy, so the next task waits in its inbox, and the
    // agent can still end it.
    let mut failed = home.spawn(&["run", "--wait", "Break", "this."]);
    let second: TaskId = BufReader::new(failed.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap()
        .parse()
        .unwrap();
    agent.report(second, "failed", "It cannot be done.");
    let output = failed.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text(&output)
            .1
            .contains("the task failed: It cannot be done."),
        "{}",
        text(&output).1
    );

    let mut cancelled = home.spawn(&["run", "--wait", "Drop", "this."]);
    let third: TaskId = BufReader::new(cancelled.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap()
        .parse()
        .unwrap();
    until(&home, &["tasks"], &third.to_string()[..8]);
    assert!(
        home.bot(&["task", &third.to_string(), "--cancel"])
            .status
            .success()
    );
    let output = cancelled.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output).1.contains("the task was cancelled"));
    stop(served).await;
}

/// A line the bot reports twice prints twice, each time it is reported, and
/// the task is named by its id in either case.
#[tokio::test(flavor = "multi_thread")]
async fn waiting_prints_a_line_the_bot_says_twice_each_time_it_says_it() {
    let home = Home::new();
    let served = serve(&home).await;

    let mut waiting = home.spawn(&["run", "--wait", "Say", "it", "twice."]);
    let stdout = waiting.stdout.take().unwrap();
    let (sent, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sent.send(line).is_err() {
                break;
            }
        }
    });
    let next = || lines.recv_timeout(PATIENCE).expect("the next line");
    let task: TaskId = next().parse().unwrap();
    let agent = home.agent();
    agent.report(task, "status", "Reading.");
    assert_eq!(next(), "Reading.");
    agent.report(task, "status", "Reading.");
    assert_eq!(next(), "Reading.", "a repeat is printed as it is said");
    agent.report(task, "done", "Finished.");
    assert_eq!(next(), "Finished.");
    assert!(waiting.wait().unwrap().success());

    let shown = text(&home.bot(&["task", &task.to_string().to_uppercase()])).0;
    assert!(shown.contains("Say it twice."), "{shown}");
    stop(served).await;
}

/// The bot and the project are named as the page says, and what cannot be
/// found is said.
#[tokio::test(flavor = "multi_thread")]
async fn the_bot_and_the_project_are_named_as_the_page_says() {
    let home = Home::new();
    let served = serve(&home).await;
    let folder = home.path().join("notes");
    std::fs::create_dir(&folder).unwrap();

    // A path, relative to where `botd` ran, opens a project there.
    let by_path = run(
        &home,
        &["--project", "./notes", "--title", "Notes work", "Write."],
    );
    let shown = until(&home, &["task", &by_path.to_string()], "project");
    let canonical = folder.canonicalize().unwrap();
    assert!(
        shown.contains(&format!("project  notes ({})", canonical.display())),
        "{shown}"
    );
    assert!(
        shown.starts_with(&by_path.to_string()) && shown.contains("\nNotes work\n"),
        "{shown}"
    );
    // The title of that project names it.
    let by_name = run(
        &home,
        &["--project", "notes", "--bot", "chief", "Write", "more."],
    );
    let shown = until(&home, &["task", &by_name.to_string()], "project");
    assert!(
        shown.contains(&format!("({})", canonical.display())),
        "{shown}"
    );

    let failed = |args: &[&str], said: &str| {
        let output = home.bot(&[&["run"], args].concat());
        let (out, err) = text(&output);
        assert!(!output.status.success() && out.is_empty(), "{out}");
        assert!(err.contains(said), "{said:?} is not in {err:?}");
    };
    failed(&["--bot", "nobody", "x"], "nobody");
    failed(&["--project", "nonesuch", "x"], "nonesuch");
    failed(&["--project", "./missing", "x"], "missing");
    failed(&["--bot", "Not A Name", "x"], "the bot's name");
    failed(&[], "no prompt");
    stop(served).await;
}

/// A task handed over after another waits on it, says so, and stops waiting
/// when the link is taken away or the other task is done.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_comes_after_another_from_the_command_line() {
    let home = Home::new();
    let served = serve(&home).await;
    let first = run(&home, &["Merge", "the", "first."]);
    let first_prefix = first.to_string()[..8].to_owned();
    let output = home.bot(&[
        "run",
        "--finish-after",
        &first_prefix,
        "Merge",
        "the",
        "second.",
    ]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    let second: TaskId = out.trim().parse().unwrap();
    let second_prefix = second.to_string()[..8].to_owned();

    let shown = until(&home, &["task", &second_prefix], "waits    to finish on");
    assert!(shown.contains(&first_prefix), "{shown}");
    assert!(shown.contains("finish_after"), "{shown}");
    let (out, _) = text(&home.bot(&["task", &first_prefix]));
    assert!(
        out.contains("before") && out.contains(&second_prefix[..6]),
        "{out}"
    );

    let unlinked = home.bot(&["task", &second_prefix, "--not-after", &first_prefix]);
    let (_, err) = text(&unlinked);
    assert!(unlinked.status.success(), "{err}");
    assert!(err.contains("no longer comes after"), "{err}");
    let (out, _) = text(&home.bot(&["task", &second_prefix]));
    assert!(!out.contains("waits"), "{out}");

    let linked = home.bot(&["task", &second_prefix, "--after", &first_prefix]);
    let (_, err) = text(&linked);
    assert!(linked.status.success(), "{err}");
    assert!(err.contains("starts after"), "{err}");
    until(&home, &["task", &second_prefix], "waits    to start on");

    // A link back would make a loop, and is refused with why.
    let looped = home.bot(&["task", &first_prefix, "--after", &second_prefix]);
    assert!(!looped.status.success());
    assert!(text(&looped).1.contains("loop"), "{}", text(&looped).1);
    stop(served).await;
}

/// Only a completed prerequisite releases an existing link. A restart must
/// retain each blocked task and the reason it cannot proceed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn order_after_restart_keeps_failed_and_cancelled_prerequisites() {
    let home = Home::new();
    home.write_config("[memory]\nserver = \"off\"\n");
    let served = serve(&home).await;
    let failed = run(&home, &["Check draft"]);
    let cancelled = run(&home, &["Check notes"]);
    let start = run(&home, &["--after", &failed.to_string(), "Prepare copy"]);
    let finish = run(
        &home,
        &["--finish-after", &cancelled.to_string(), "Review copy"],
    );
    home.agent().report(failed, "failed", "Draft missing.");
    let cancel = home.bot(&["task", &cancelled.to_string(), "--cancel"]);
    assert!(cancel.status.success(), "{}", text(&cancel).1);

    let detail = |id: TaskId| {
        let result = home.bot(&["task", &id.to_string(), "--json"]);
        assert!(result.status.success(), "{}", text(&result).1);
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let check = || {
        for (id, prerequisite, kind, phase) in [
            (start, failed, "start_after", "failed"),
            (finish, cancelled, "finish_after", "cancelled"),
        ] {
            let expected = json!([{"task": prerequisite, "kind": kind}]);
            let task = detail(id);
            assert_eq!(task["summary"]["id"], json!(id));
            assert_eq!(task["summary"]["after"], expected);
            assert_eq!(task["summary"]["waiting_on"], expected);
            let prior = detail(prerequisite);
            assert_eq!(prior["summary"]["phase"], phase);
            assert_eq!(prior["before"], json!([id]));
        }
    };
    check();
    stop(served).await;
    let restarted = serve(&home).await;
    check();
    stop(restarted).await;
}
