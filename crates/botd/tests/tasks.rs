//! `bot run`, `bot tasks` and `bot task` against a real server whose fake
//! provider holds each turn open. The test plays the agent: it reads the
//! token the fake logged for the bot's thread and calls the tool endpoint
//! with it, as the bot would.

use std::io::{BufRead as _, BufReader, Read as _};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use botd_client::domain::{ProviderInstanceId, TaskId};
use botd_config::Sources;
use botd_engine::ProviderDriver;
use botd_engine::fake::{FakeDriver, FakeProgram};
use botd_server::Server;
use serde_json::{Value, json};
use support::Home;
use tokio::sync::oneshot;

mod support;

#[test]
fn fake_provider() {
    if botd_engine::fake::is_child() {
        botd_engine::fake::run_child();
    }
}

const PATIENCE: Duration = Duration::from_secs(30);

/// Every turn starts and never ends, so the session stays open and its
/// token stays good.
const HELD: &str = "started\nhang";

impl Home {
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bot"));
        command
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(self.path());
        command
    }

    fn bot(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run bot")
    }

    /// `bot` left running, with its output piped.
    fn spawn(&self, args: &[&str]) -> Child {
        self.command(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run bot")
    }

    /// The token and URL the fake logged for each session opened, in order.
    fn granted(&self) -> Vec<(String, String)> {
        std::fs::read_to_string(self.path().join("fake.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.strip_prefix("sent tools "))
            .map(|l| {
                let mut parts = l.split(' ').skip(1);
                (
                    parts.next().unwrap().to_owned(),
                    parts.next().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// The bot's token and the endpoint, once its first session is open.
    fn agent(&self) -> Agent {
        let until = Instant::now() + PATIENCE;
        loop {
            if let Some((url, token)) = self.granted().into_iter().next() {
                return Agent { url, token };
            }
            assert!(Instant::now() < until, "the bot's session never opened");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The bot's own thread, calling its tools.
struct Agent {
    url: String,
    token: String,
}

impl Agent {
    /// Calls a tool and answers what it said, as JSON.
    fn call(&self, name: &str, arguments: &Value) -> Value {
        use std::io::Write as _;
        let message = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        })
        .to_string();
        let host = self.url.strip_prefix("http://").unwrap();
        let host = host.split('/').next().unwrap();
        let mut stream = std::net::TcpStream::connect(host).unwrap();
        write!(
            stream,
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
             Authorization: Bearer {}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n\r\n{message}",
            self.token,
            message.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let body = answer.split_once("\r\n\r\n").unwrap().1;
        let result = &serde_json::from_str::<Value>(body).unwrap()["result"];
        assert_eq!(result["isError"], false, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    fn report(&self, task: TaskId, report: &str, text: &str) {
        self.call(
            "report_task",
            &json!({"task": task, "report": report, "text": text}),
        );
    }
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Runs `bot` with `args` until its output holds `wanted`.
fn until(home: &Home, args: &[&str], wanted: &str) -> String {
    let until = Instant::now() + PATIENCE;
    loop {
        let (out, err) = text(&home.bot(args));
        if out.contains(wanted) {
            return out;
        }
        assert!(
            Instant::now() < until,
            "`bot {}` never said {wanted:?}: {out}{err}",
            args.join(" ")
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Hands the bot work and answers the task.
fn run(home: &Home, args: &[&str]) -> TaskId {
    let output = home.bot(&[&["run"], args].concat());
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    out.trim()
        .parse()
        .unwrap_or_else(|e| panic!("{out:?}: {e}"))
}

/// A server in this process with the fake as its only provider.
async fn serve(home: &Home) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
        key_names: None,
    })
    .unwrap()
    .config;
    let server = Server::start(&paths, &config, |ledger| {
        let driver: Arc<dyn ProviderDriver> = Arc::new(FakeDriver::new(
            ProviderInstanceId("fake".to_owned()),
            FakeProgram {
                program: std::env::current_exe().unwrap(),
                args: [
                    "fake_provider",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ]
                .map(str::to_owned)
                .to_vec(),
            },
            HELD,
            Some(home.path().join("fake.log")),
            Arc::clone(ledger),
        ));
        vec![driver]
    })
    .await
    .unwrap();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    (stop, task)
}

async fn stop(served: (oneshot::Sender<()>, tokio::task::JoinHandle<()>)) {
    let _ = served.0.send(());
    served.1.await.unwrap();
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

    // A path, relative to where `bot` ran, opens a project there.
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
