//! What the tests of `botd run`, `botd capture` and `botd decide` share: a real
//! server whose fake harness holds each turn open, and an agent that calls
//! the tool endpoint with the token the fake logged for the bot's thread, as
//! the bot would. A test binary that wants it declares
//! `#[path = "support/held.rs"] mod held;`, since the others have
//! `Home` methods of their own.

#![allow(dead_code, reason = "each test binary uses part of the support")]

use std::io::Read as _;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use botd_client::domain::{ProfileId, TaskId};
use botd_config::Sources;
use botd_engine::HarnessDriver;
use botd_engine::fake::{FakeDriver, FakeProgram};
use botd_server::Server;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::support::Home;

pub const PATIENCE: Duration = Duration::from_secs(30);

/// Every turn starts and never ends, so the session stays open and its
/// token stays good.
pub const HELD: &str = "started\nhang";

impl Home {
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_botd"));
        command
            .args(args)
            .env_clear()
            .envs(self.vars())
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .current_dir(self.path());
        command
    }

    pub fn bot(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run bot")
    }

    /// `botd` left running, with its output piped.
    pub fn spawn(&self, args: &[&str]) -> Child {
        self.command(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run bot")
    }

    /// The token and URL the fake logged for each session opened, in order.
    pub fn granted(&self) -> Vec<(String, String)> {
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
    pub fn agent(&self) -> Agent {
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
pub struct Agent {
    url: String,
    token: String,
}

impl Agent {
    /// Calls a tool and answers what it said, as JSON.
    pub fn call(&self, name: &str, arguments: &Value) -> Value {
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

    pub fn report(&self, task: TaskId, report: &str, text: &str) {
        self.call(
            "report_task",
            &json!({"task": task, "report": report, "text": text}),
        );
    }
}

pub fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// Runs `botd` with `args` until its output holds `wanted`.
pub fn until(home: &Home, args: &[&str], wanted: &str) -> String {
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
pub fn run(home: &Home, args: &[&str]) -> TaskId {
    let output = home.bot(&[&["run"], args].concat());
    let (out, err) = text(&output);
    assert!(output.status.success(), "{err}");
    out.trim()
        .parse()
        .unwrap_or_else(|e| panic!("{out:?}: {e}"))
}

/// A server in this process with the fake as its only harness.
pub async fn serve(home: &Home) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    serve_with(home, |_, _| {}).await
}

pub async fn serve_with(
    home: &Home,
    setup: impl FnOnce(&mut Server, &botd_config::Config),
) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let paths = home.paths();
    let config = botd_config::load(&Sources {
        paths: &paths,
        project_root: None,
        env: &[],
        flags: &[],
    })
    .unwrap()
    .config;
    let mut server = Server::start(&paths, &config, |ledger| {
        let driver: Arc<dyn HarnessDriver> = Arc::new(FakeDriver::new(
            ProfileId("fake".to_owned()),
            FakeProgram {
                program: std::env::current_exe().unwrap(),
                args: ["fake_harness", "--exact", "--nocapture", "--test-threads=1"]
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
    setup(&mut server, &config);
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(server.run(async {
        let _ = stopped.await;
    }));
    (stop, task)
}

pub async fn stop(served: (oneshot::Sender<()>, tokio::task::JoinHandle<()>)) {
    let _ = served.0.send(());
    served.1.await.unwrap();
}
