//! `bot log` against a real server, with the fake provider as a real child
//! process: the listing and its filters, spans, one step in full, a
//! statement, the follow mode and a prune.

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use botd_client::domain::{ProviderInstanceId, ThreadId};
use botd_config::Sources;
use botd_engine::ProviderDriver;
use botd_engine::fake::{FakeDriver, FakeProgram};
use botd_server::Server;
use serde_json::Value;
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

/// One turn that streams, says and completes, with no decision to take.
const SCRIPT: &str = "
started
stream hello from the fake
say hi there
complete
";

impl Home {
    fn bot(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run bot")
    }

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

    /// A session on a project folder, and its thread.
    fn session(&self, prompt: &str) -> ThreadId {
        let project = self.path().join("demo");
        std::fs::create_dir_all(&project).unwrap();
        let new = self.bot(&["new", "--project", project.to_str().unwrap(), prompt]);
        let (out, err) = text(&new);
        assert!(new.status.success(), "{err}");
        out.trim()
            .parse()
            .unwrap_or_else(|e| panic!("{out:?}: {e}"))
    }

    /// The rows `bot log --json` prints for `args`.
    fn rows(&self, args: &[&str]) -> Vec<Value> {
        let mut all = vec!["log", "--json"];
        all.extend(args);
        let output = self.bot(&all);
        let (out, err) = text(&output);
        assert!(output.status.success(), "{err}");
        out.lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{l:?}: {e}")))
            .collect()
    }

    /// Says that no step matches `args`.
    fn none(&self, args: &[&str]) {
        assert_eq!(self.rows(args), Vec::<Value>::new(), "{args:?}");
    }

    /// The rows of `args`, which are not none.
    fn some(&self, args: &[&str]) -> Vec<Value> {
        let rows = self.rows(args);
        assert_ne!(rows, Vec::<Value>::new(), "{args:?}");
        rows
    }

    /// The rows of `args`, asked again until `ready` holds of them, since
    /// the steps of an action reach the database a moment after it.
    fn rows_when(&self, args: &[&str], ready: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let rows = self.rows(args);
            if ready(&rows) {
                return rows;
            }
            assert!(Instant::now() < deadline, "never ready: {rows:#?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn kinds(rows: &[Value]) -> Vec<&str> {
    rows.iter()
        .map(|r| r["kind"].as_str().expect("a kind"))
        .collect()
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
            SCRIPT,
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

/// A session that has taken its turn and written all of it: the last event
/// of the turn is in the log, and two reads a moment apart agree.
fn settled(home: &Home) -> (ThreadId, Vec<Value>) {
    let thread = home.session("say hi");
    let id = thread.to_string();
    let args = ["--thread", id.as_str()];
    let mut rows = home.rows_when(&args, |rows| {
        let kinds = kinds(rows);
        kinds.contains(&"reply.received") && kinds.contains(&"event.turn_settled")
    });
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let again = home.rows(&args);
        if again == rows {
            return (thread, rows);
        }
        rows = again;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bot_log_lists_the_steps_of_a_session() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let (thread, rows) = settled(&home);
    let id = thread.to_string();

    // The newest steps, oldest first, each on one line: the short id, the
    // time, the kind, whose it is, and the summary.
    let output = home.bot(&["log", "--thread", &id]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), rows.len(), "{out}");
    let times: Vec<&str> = lines.iter().map(|l| &l[10..33]).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "{out}");
    for (line, row) in lines.iter().zip(&rows) {
        let full = row["id"].as_str().unwrap().replace('-', "");
        assert!(line.starts_with(&full[full.len() - 8..]), "{line}");
        assert!(line.contains(row["kind"].as_str().unwrap()), "{line}");
    }
    assert!(out.contains("session.started"), "{out}");

    // What a session did includes the events its commands made.
    let events = home.some(&["--thread", &id, "--kind", "event.*"]);
    assert!(kinds(&events).iter().all(|k| k.starts_with("event.")));
    // A pattern, several of them, and a text in the summary or the body.
    let some = home.rows(&["--thread", &id, "--kind", "prompt.*", "--kind", "reply.*"]);
    // The fake streams a message and then says another: two replies.
    assert_eq!(
        kinds(&some),
        ["prompt.sent", "reply.received", "reply.received"]
    );
    let none = home.bot(&["log", "--thread", &id, "--grep", "no step says this"]);
    assert!(none.status.success());
    assert_eq!(text(&none), (String::new(), "no steps match\n".to_owned()));
    // A bot's, a session's and a task's, which no row has yet.
    home.none(&["--task", "anything"]);
    home.none(&["--bot", "scout"]);
    assert_eq!(home.rows(&["--session", &id]).len(), rows.len());

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listing_pages_in_both_orders_and_takes_times() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let (thread, rows) = settled(&home);
    let id = thread.to_string();
    let total = rows.len();
    assert!(total > 4, "{rows:#?}");

    let ids = |rows: &[Value]| -> Vec<String> {
        rows.iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    };
    // Oldest first, two at a time, by the cursor the command prints.
    let mut seen = Vec::new();
    let mut after = None::<String>;
    loop {
        let mut args = vec![
            "log", "--json", "--thread", &id, "--limit", "2", "--order", "asc",
        ];
        if let Some(cursor) = &after {
            args.extend(["--after", cursor]);
        }
        let output = home.bot(&args);
        let (out, err) = text(&output);
        assert!(output.status.success(), "{err}");
        let page: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(page.len() <= 2);
        seen.extend(ids(&page));
        after = err
            .lines()
            .find_map(|l| l.split_once("add --after '"))
            .map(|(_, rest)| rest.split_once('\'').unwrap().0.to_owned());
        if after.is_none() {
            break;
        }
        assert!(err.contains("newer steps follow"), "{err}");
    }
    assert_eq!(seen, ids(&rows));

    // Newest first prints newest first; the default reads oldest first.
    let newest = home.rows(&["--thread", &id, "--limit", "3", "--order", "desc"]);
    let default = home.rows(&["--thread", &id, "--limit", "3"]);
    let mut reversed = ids(&newest);
    reversed.reverse();
    assert_eq!(ids(&default), reversed);
    assert_eq!(ids(&newest)[0], ids(&rows)[total - 1]);

    // Times: a duration ago holds everything just made, a date in the
    // past before it holds nothing, a bad one is the command's failure.
    assert_eq!(home.rows(&["--thread", &id, "--since", "1h"]).len(), total);
    home.none(&["--thread", &id, "--until", "2020-01-01"]);
    assert_eq!(
        home.rows(&["--thread", &id, "--since", "2020-01-01"]).len(),
        total
    );
    let bad = home.bot(&["log", "--since", "yesterday-ish"]);
    assert!(!bad.status.success());
    assert!(text(&bad).1.contains("yesterday-ish"), "{}", text(&bad).1);

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn spans_show_how_long_they_ran() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let (thread, _) = settled(&home);
    let id = thread.to_string();

    let spans = home.rows_when(&["--spans", "--thread", &id], |s| {
        s.iter()
            .any(|s| s["kind"] == "model.wait" && s["open"] == false)
    });
    for span in &spans {
        let ran = span["duration_ms"].as_f64();
        assert_eq!(span["open"] == false, ran.is_some(), "{span}");
        assert!(ran.is_none_or(|ms| ms >= 0.0), "{span}");
    }
    let output = home.bot(&["log", "--spans", "--thread", &id]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    let line = out
        .lines()
        .find(|l| l.contains("model.wait"))
        .unwrap_or_else(|| panic!("{out}"));
    let ran = line
        .split_whitespace()
        .find(|w| w.ends_with("ms") || w.ends_with('s'));
    assert!(
        ran.is_some_and(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit())),
        "{line}"
    );
    // Nothing is waiting on the model any more.
    home.none(&["--open", "--kind", "model.wait", "--thread", &id]);

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn show_prints_one_step_in_full_and_sql_runs_a_statement() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let (thread, rows) = settled(&home);
    let id = thread.to_string();

    let prompt = rows.iter().find(|r| r["kind"] == "prompt.sent").unwrap();
    let full = prompt["id"].as_str().unwrap();
    let short = &full.replace('-', "")[24..];
    let output = home.bot(&["log", "show", short]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    assert!(out.contains("kind      prompt.sent"), "{out}");
    assert!(out.contains(full), "{out}");
    assert!(out.contains(&id), "{out}");
    let json = home.bot(&["log", "show", short, "--json"]);
    let shown: Value = serde_json::from_str(&text(&json).0).unwrap();
    assert_eq!(shown["id"], full);
    // A row with a body prints it, as JSON.
    if let Some(with) = rows.iter().find(|r| r["has_body"] == true) {
        let with = with["id"].as_str().unwrap().replace('-', "");
        let (out, _) = text(&home.bot(&["log", "show", &with[24..]]));
        assert!(out.contains("body:\n"), "{out}");
    }
    // A span, by the id of its start.
    let spans = home.rows(&["--spans", "--thread", &id]);
    let span = spans[0]["start_id"].as_str().unwrap().replace('-', "");
    let (out, err) = text(&home.bot(&["log", "show", &span[24..]]));
    assert!(out.contains("started"), "{out} {err}");
    // An id that names nothing, or too little of one.
    for bad in ["ffffffff", "abc"] {
        let output = home.bot(&["log", "show", bad]);
        assert!(!output.status.success(), "{bad}");
        assert_ne!(text(&output).1, "", "{bad}");
    }

    let output = home.bot(&[
        "log",
        "sql",
        "select kind, count(*) as n from steps group by kind order by kind",
    ]);
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    let mut lines = out.lines();
    assert_eq!(lines.next(), Some("kind\tn"));
    assert!(out.contains("prompt.sent\t1"), "{out}");
    let json = home.bot(&[
        "log",
        "sql",
        "--json",
        "--limit",
        "1",
        "select kind from steps",
    ]);
    let answer: Value = serde_json::from_str(&text(&json).0).unwrap();
    assert_eq!(answer["columns"], serde_json::json!(["kind"]));
    assert_eq!(answer["truncated"], true);
    // Nothing writes, and a statement cannot leave the role it runs as.
    for statement in [
        "delete from steps",
        "reset role; select 1",
        "select 1; delete from steps",
    ] {
        let output = home.bot(&["log", "sql", statement]);
        assert!(!output.status.success(), "{statement}");
        assert!(!text(&output).1.is_empty(), "{statement}");
    }
    assert_eq!(home.rows(&["--thread", &id]).len(), rows.len());

    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn prune_deletes_steps_and_never_events() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let (thread, _) = settled(&home);
    let id = thread.to_string();
    let count = |table: &str| -> u64 {
        let output = home.bot(&["log", "sql", &format!("select count(*) from {table}")]);
        text(&output).0.lines().nth(1).unwrap().parse().unwrap()
    };
    let events = count("events");
    assert!(events > 0);
    assert!(count("steps") > 0);

    // A date long ago takes nothing.
    let none = home.bot(&["log", "prune", "--before", "2020-01-01"]);
    assert!(none.status.success());
    assert!(
        text(&none).1.contains("pruned 0 steps"),
        "{}",
        text(&none).1
    );
    // Everything recorded so far goes, and the prune says that it did.
    let pruned = home.bot(&["log", "prune", "--before", "0s"]);
    let (_, err) = text(&pruned);
    assert!(pruned.status.success(), "{err}");
    assert!(!err.contains("pruned 0 steps"), "{err}");
    assert_eq!(count("events"), events);
    let left = home.rows_when(&["--kind", "log.pruned"], |rows| !rows.is_empty());
    assert_eq!(left.len(), 1);
    home.none(&["--kind", "prompt.sent"]);
    // The events of the session are still there to read.
    home.some(&["--thread", &id, "--kind", "event.*"]);
    let bad = home.bot(&["log", "prune", "--before", "someday"]);
    assert!(!bad.status.success());

    stop.send(()).unwrap();
    served.await.unwrap();
}

/// `bot log -f` prints the last steps, then each new one as it comes, and
/// none twice, and none of the older steps it did not print at first.
#[tokio::test(flavor = "multi_thread")]
async fn follow_prints_new_steps_once() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let (before, earlier) = settled(&home);
    let mut child: Child = home
        .command(&["log", "-f", "--json", "--limit", "2"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("bot log -f starts");
    let (lines, heard) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                break;
            }
        }
    });
    let next = || -> Option<Value> {
        let line = heard.recv_timeout(Duration::from_millis(500)).ok()?;
        Some(serde_json::from_str(&line).unwrap())
    };

    // The last two steps of the session that was there, and nothing more.
    let mut first = Vec::new();
    let deadline = Instant::now() + PATIENCE;
    while first.len() < 2 {
        assert!(Instant::now() < deadline, "followed only {first:?}");
        first.extend(next());
    }
    std::thread::sleep(Duration::from_secs(3));
    first.extend(std::iter::from_fn(next));
    // The last two in the order they were written, which is the order -f
    // goes by. The order of `earlier` is the order the steps happened in,
    // and a step can be stamped a few microseconds before the event of the
    // command it belongs to while the event is written first.
    let mut written: Vec<&Value> = earlier.iter().collect();
    written.sort_by_key(|row| (row["written"].as_str(), row["id"].as_str()));
    let last_two: Vec<&Value> = written.iter().rev().take(2).rev().copied().collect();
    assert_eq!(first.iter().collect::<Vec<_>>(), last_two);

    // Then the steps of a new one, each once.
    let thread = home.session("say hi again").to_string();
    let mut seen = Vec::new();
    let deadline = Instant::now() + PATIENCE;
    while !seen
        .iter()
        .any(|r: &Value| r["kind"] == "turn" && r["phase"] == "end")
    {
        assert!(Instant::now() < deadline, "followed only {seen:?}");
        seen.extend(next());
    }
    std::thread::sleep(Duration::from_secs(3));
    seen.extend(std::iter::from_fn(next));
    let mut ids: Vec<&str> = seen.iter().map(|r| r["id"].as_str().unwrap()).collect();
    ids.sort_unstable();
    let total = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), total, "a step printed twice: {seen:#?}");
    for row in &seen {
        assert_eq!(
            row["thread"],
            thread.as_str(),
            "{row} is not of the new session {before}"
        );
    }
    assert!(kinds(&seen).contains(&"session.started"));

    child.kill().unwrap();
    child.wait().unwrap();
    stop.send(()).unwrap();
    served.await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn bot_sessions_grep_finds_the_sessions_that_said_it() {
    let home = Home::new();
    let (stop, served) = serve(&home).await;
    let (quiet, _) = settled(&home);
    let zebras = home.session("count the zebras");
    let id = zebras.to_string();
    home.rows_when(&["--thread", id.as_str()], |rows| {
        kinds(rows).contains(&"prompt.sent")
    });

    let found = home.bot(&["sessions", "--grep", "ZEBRAS"]);
    let (out, err) = text(&found);
    assert!(found.status.success(), "{err}");
    assert!(out.contains(&id), "{out}");
    assert!(!out.contains(&quiet.to_string()), "{out}");
    assert_eq!(out.lines().count(), 1, "{out}");

    let none = home.bot(&["sessions", "--grep", "no session says this"]);
    assert!(none.status.success());
    assert_eq!(text(&none), (String::new(), "no sessions\n".to_owned()));

    stop.send(()).unwrap();
    served.await.unwrap();
}
