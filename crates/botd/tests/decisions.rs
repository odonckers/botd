//! `botd capture` and `botd decide`, and `botd run --wait` showing what a task
//! waits on, against a real server whose fake harness holds each turn open.
//! The test plays the agent: it calls the tool endpoint with the token the
//! fake logged for the bot's thread, as the bot would.

use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Stdio;
use std::sync::mpsc::Receiver;

use botd_client::domain::TaskId;
use held::{PATIENCE, run, serve, stop, text, until};
use serde_json::json;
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

/// The lines a process prints, as they come.
fn lines(stream: impl std::io::Read + Send + 'static) -> Receiver<String> {
    let (sent, lines) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            if sent.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

/// Reads lines until one holds `wanted`, and answers it.
fn until_line(lines: &Receiver<String>, wanted: &str) -> String {
    loop {
        let line = lines.recv_timeout(PATIENCE).expect("the next line");
        if line.contains(wanted) {
            return line;
        }
    }
}

/// A thought handed over from the command line, as words and on standard
/// input, is stored and read by the bot, which files it as a task.
#[tokio::test(flavor = "multi_thread")]
async fn a_thought_is_handed_over_from_the_command_line_and_the_bot_files_it() {
    let home = Home::new();
    let served = serve(&home).await;

    let output = home.bot(&["capture", "Water", "the", "plants."]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    assert!(err.contains("chief took the thought"), "{err}");
    let capture = out.trim().to_owned();
    assert_eq!(capture.len(), 36, "{out:?}");

    // The bot reads it in its standing thread, and files it.
    let agent = home.agent();
    let filed = agent.call(
        "file_capture",
        &json!({"capture": capture, "filing": "task"}),
    );
    let task: TaskId = filed["task"].as_str().unwrap().parse().unwrap();
    let listed = until(&home, &["tasks"], "Water the plants.");
    assert!(listed.contains(&task.to_string()[..8]), "{listed}");

    // Standard input is the thought for `-`.
    let mut piped = home
        .command(&["capture", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    piped
        .stdin
        .take()
        .unwrap()
        .write_all(b"Rename the old API.\n")
        .unwrap();
    let piped = piped.wait_with_output().unwrap();
    assert!(piped.status.success(), "{}", text(&piped).1);
    assert_ne!(
        text(&piped).0.trim(),
        capture,
        "another thought, another id"
    );
    stop(served).await;
}

/// What cannot be handed over is said, and nothing is stored.
#[tokio::test(flavor = "multi_thread")]
async fn a_thought_that_cannot_be_handed_over_says_why() {
    let home = Home::new();
    let served = serve(&home).await;

    let empty = home.bot(&["capture"]);
    assert_eq!(empty.status.code(), Some(1));
    assert!(text(&empty).1.contains("no thought"), "{}", text(&empty).1);

    let nobody = home.bot(&["capture", "--bot", "nobody", "A", "thought."]);
    assert_eq!(nobody.status.code(), Some(1));
    assert!(text(&nobody).1.contains("chief"), "{}", text(&nobody).1);

    let nowhere = home.bot(&["capture", "--project", "nonesuch", "A", "thought."]);
    assert_eq!(nowhere.status.code(), Some(1));
    assert!(
        text(&nowhere).1.contains("nonesuch"),
        "{}",
        text(&nowhere).1
    );
    assert_eq!(text(&nowhere).0, "");
    stop(served).await;
}

/// A thought filed as a note on a task is a line of its journal that
/// `botd task` shows as a note, and `--wait` does not print as progress.
#[tokio::test(flavor = "multi_thread")]
async fn a_note_is_shown_by_bot_task_and_is_not_progress() {
    let home = Home::new();
    let served = serve(&home).await;

    let mut waiting = home.spawn(&["run", "--wait", "Build", "it."]);
    let stdout = lines(waiting.stdout.take().unwrap());
    let task: TaskId = stdout.recv_timeout(PATIENCE).unwrap().parse().unwrap();
    let agent = home.agent();
    let captured = home.bot(&["capture", "Mind", "the", "cache."]);
    assert!(captured.status.success(), "{}", text(&captured).1);
    let capture = text(&captured).0.trim().to_owned();
    agent.call(
        "file_capture",
        &json!({"capture": capture, "filing": "note", "task": task, "text": "Mind the cache."}),
    );
    let shown = until(&home, &["task", &task.to_string()], "note: Mind the cache.");
    assert!(shown.contains("journal"), "{shown}");
    agent.report(task, "status", "Reading.");
    agent.report(task, "done", "Built.");
    let rest: Vec<String> = stdout.iter().collect();
    assert_eq!(rest, ["Reading.", "Built."], "a note is not a status line");
    assert!(waiting.wait().unwrap().success());
    stop(served).await;
}

/// A decision an agent raised for a task is told by `--wait`, listed by
/// `botd decide` and answered by the start of its id with an option in any
/// case. What the agent wrote reaches the terminal as words.
#[tokio::test(flavor = "multi_thread")]
async fn a_decision_is_told_listed_and_answered_from_the_command_line() {
    let home = Home::new();
    let served = serve(&home).await;

    let mut waiting = home.spawn(&["run", "--wait", "Decide", "this."]);
    let stdout = lines(waiting.stdout.take().unwrap());
    let stderr = lines(waiting.stderr.take().unwrap());
    let task: TaskId = stdout.recv_timeout(PATIENCE).unwrap().parse().unwrap();
    let agent = home.agent();
    let raised = agent.call(
        "raise_decision",
        &json!({
            "question": "Ship\u{1b}]0;owned\u{7} it?",
            "options": ["yes", "no"],
            "task": task,
        }),
    );
    let decision = raised["decision"].as_str().unwrap().to_owned();

    let told = until_line(&stderr, "waiting on you:");
    assert!(
        told.contains("question from bot chief: Ship ]0;owned  it? [yes, no]"),
        "{told:?}"
    );
    assert!(told.contains(&decision), "{told:?}");
    assert!(!told.chars().any(char::is_control), "{told:?}");

    let listed = until(&home, &["decide"], &decision);
    let line = listed.lines().find(|l| l.contains(&decision)).unwrap();
    assert!(
        line.contains("question from bot chief: Ship ]0;owned  it? [yes, no]"),
        "{line:?}"
    );
    assert!(line.contains("(task "), "{line:?}");
    assert!(
        !listed.chars().any(|c| c.is_control() && c != '\n'),
        "{listed:?}"
    );
    let tasks = text(&home.bot(&["tasks"])).0;
    assert!(tasks.contains("(waiting on you)"), "{tasks}");

    // Words that are not an option are the person's own, and an id's start
    // names the decision.
    let unknown = home.bot(&["decide", "ffffffff", "yes"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(
        text(&unknown)
            .1
            .contains("no open decision has the id ffffffff"),
        "{}",
        text(&unknown).1
    );
    let none = home.bot(&["decide", &decision[..8]]);
    assert_eq!(none.status.code(), Some(1));
    assert!(
        text(&none).1.contains("give the answer"),
        "{}",
        text(&none).1
    );
    let pairs = home.bot(&["decide", &decision[..8], "-a", "q=yes"]);
    assert_eq!(pairs.status.code(), Some(1), "{}", text(&pairs).1);

    let answered = home.bot(&["decide", &decision[..8], "YES"]);
    assert!(answered.status.success(), "{}", text(&answered).1);
    assert!(text(&answered).1.contains(&format!("answered {decision}")));
    let until_gone = std::time::Instant::now() + PATIENCE;
    while text(&home.bot(&["decide"])).0.contains(&decision) {
        assert!(
            std::time::Instant::now() < until_gone,
            "the decision stayed"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let again = home.bot(&["decide", &decision[..8], "no"]);
    assert_eq!(
        again.status.code(),
        Some(1),
        "an answered decision is not open"
    );

    agent.report(task, "done", "Decided.");
    assert!(waiting.wait().unwrap().success());
    stop(served).await;
}

/// An item that botd raised has no answer, and the command says so.
#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_needs_attention_is_listed_and_has_no_answer() {
    let home = Home::new();
    let served = serve(&home).await;

    let task = run(&home, &["Look", "at", "it."]);
    let agent = home.agent();
    // The test server has a memory server configured and none running.
    let listed = until(&home, &["decide"], "needs attention:");
    let line = listed
        .lines()
        .find(|l| l.contains("needs attention:"))
        .unwrap();
    let id = line.split_whitespace().next().unwrap();
    let refused = home.bot(&["decide", &id[..8], "ok"]);
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        text(&refused).1.contains("has no answer"),
        "{}",
        text(&refused).1
    );
    agent.report(task, "done", "Looked.");
    stop(served).await;
}

/// A command sent again under the id it was first sent under does nothing
/// more, so a person whose first try gave no answer can run it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_command_id_makes_a_second_try_of_a_thought_or_an_answer_do_nothing_more() {
    let home = Home::new();
    let served = serve(&home).await;
    let id = "0193b0a1-5e2c-7d11-8a30-3c6f7d8e9a01";

    let first = home.bot(&["capture", "--command-id", id, "Water", "the", "plants."]);
    assert!(first.status.success(), "{}", text(&first).1);
    let again = home.bot(&["capture", "--command-id", id, "Water", "the", "plants."]);
    assert!(again.status.success(), "{}", text(&again).1);
    assert_eq!(text(&first).0, text(&again).0, "one thought, stored once");
    let another = home.bot(&["capture", "Water", "the", "plants."]);
    assert_ne!(text(&another).0, text(&first).0, "no id, another thought");
    let notice = home.bot(&["capture", "--command-id", "not-an-id", "A", "thought."]);
    assert!(!notice.status.success());
    assert!(text(&notice).1.contains("not-an-id"), "{}", text(&notice).1);

    let task = run(&home, &["Decide", "once."]);
    let agent = home.agent();
    let raised = agent.call(
        "raise_decision",
        &json!({"question": "Ship it?", "options": ["yes", "no"], "task": task}),
    );
    let decision = raised["decision"].as_str().unwrap().to_owned();
    until(&home, &["decide"], &decision);
    let answer_id = "0193b0a2-0f71-7a3b-9c45-5d6e7f8a9b01";
    let answered = home.bot(&["decide", &decision[..8], "--command-id", answer_id, "yes"]);
    assert!(answered.status.success(), "{}", text(&answered).1);
    // The answer closed the decision, so a second try finds nothing open and
    // says that an earlier try under the id is the likely reason.
    let again = home.bot(&["decide", &decision[..8], "--command-id", answer_id, "yes"]);
    assert_eq!(again.status.code(), Some(1));
    assert!(
        text(&again).1.contains("answered already"),
        "{}",
        text(&again).1
    );
    let other = home.bot(&["decide", &decision[..8], "no"]);
    assert_eq!(other.status.code(), Some(1), "another answer is too late");
    stop(served).await;
}
