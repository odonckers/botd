//! The adapter driving a stand-in ACP agent that plays a script, as a real
//! child process in the ledger, through the harness traits.
//!
//! The stand-in is this test binary: [`standin`] plays the script named in
//! its environment when a wrapper script starts it in place of the agent.
//! Each start of the wrapper plays the next script of the rig, so the
//! driver's discovery uses the first and the sessions the ones after. The
//! wrapper also records the environment and arguments it was started with.
//!
//! Script steps, one per line:
//! - `expect <method>` reads a line and requires that method. A request's id
//!   becomes the one `reply` and `replyerr` answer.
//! - `reply <json>`, `replyerr <code> <message>`, `emit <json>` and
//!   `ask <json>` write a line.
//! - `expectreply` reads a line, which is the answer to an `ask`.
//! - `exit <code>` ends the agent; a script that runs out waits for the end
//!   of its input, as an agent does.
//!
//! The real `vibe-acp` is checked by hand, not here: it needs a Python
//! install and answers a turn only with a Mistral key.

#![allow(
    dead_code,
    unused_imports,
    reason = "each test binary uses part of the support"
)]

pub use std::collections::BTreeMap;
pub use std::ffi::OsString;
pub use std::io::{BufRead as _, Write as _};
pub use std::path::PathBuf;
pub use std::sync::Arc;
pub use std::time::Duration;

pub use botd_harness::domain::{
    Enforcement, Feature, HarnessContent, ModelId, ModelSelection, NativeThreadRef, PermissionMode,
    ProfileId, RequestAnswer, RequestDetails, ThreadId, ToolKind, Tools, TurnId, TurnOutcome,
    UserMessage,
};
pub use botd_harness::{
    EnsureThread, Environment, HarnessDriver, HarnessError, HarnessEvent, OpenSession, Probe,
    ProcessLedger, ServerInstanceId, Session, Skill, ThreadDisposition, ToolEndpoint, TurnInput,
};
pub use botd_harness_acp::Settings;
pub use serde_json::{Value, json};
pub use tempfile::TempDir;
pub use tokio::sync::mpsc;

pub const SCRIPT_ENV: &str = "BOTD_STANDIN_SCRIPT";
pub const LOG_ENV: &str = "BOTD_STANDIN_LOG";
pub const WAIT: Duration = Duration::from_secs(20);

pub const WRAPPER: &str = r#"#!/bin/sh
d="$BOTD_STANDIN_DIR"
n=$(cat "$d/count" 2>/dev/null || echo 0)
n=$((n + 1))
echo "$n" > "$d/count"
env > "$d/env.$n"
printf '%s\n' "$@" > "$d/args.$n"
script="$d/script.$n"
[ -f "$script" ] || script="$d/script.last"
BOTD_STANDIN_SCRIPT="$script" exec "$BOTD_STANDIN_EXE" --exact support::standin --nocapture --test-threads=1
"#;

/// The stand-in's entry. A no-op in an ordinary test run.
#[test]
pub fn standin() {
    if let Ok(script) = std::env::var(SCRIPT_ENV) {
        play(&script);
    }
}

pub fn play(script: &str) -> ! {
    let log = std::env::var(LOG_ENV).expect("a log");
    let log = |line: &str| {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .expect("log opens");
        writeln!(file, "{line}").expect("log writes");
    };
    let mut stdin = std::io::stdin().lock().lines();
    let mut stdout = std::io::stdout().lock();
    // libtest has printed `test standin ... ` with no newline: end it.
    writeln!(stdout).expect("stdout writes");
    let mut id = Value::Null;
    let mut put = |value: Value| {
        writeln!(stdout, "{value}").expect("stdout writes");
        stdout.flush().expect("stdout flushes");
    };
    for step in std::fs::read_to_string(script).expect("script").lines() {
        let (op, arg) = step.split_once(' ').unwrap_or((step, ""));
        match op {
            "" | "#" => {}
            "expect" => {
                let line = stdin.next().expect("a line").expect("stdin reads");
                log(&line);
                let value: Value = serde_json::from_str(&line).expect("json");
                if value["method"].as_str() != Some(arg) {
                    eprintln!("stand-in expected {arg}, got {line}");
                    std::process::exit(3);
                }
                if !value["id"].is_null() {
                    id = value["id"].clone();
                }
            }
            "expectreply" => log(&stdin.next().expect("a line").expect("stdin reads")),
            "reply" => put(json!({"jsonrpc": "2.0", "id": id, "result": parse(arg)})),
            "replyerr" => {
                let (code, message) = arg.split_once(' ').expect("code and message");
                let error = json!({"code": code.parse::<i64>().expect("code"), "message": message});
                put(json!({"jsonrpc": "2.0", "id": id, "error": error}));
            }
            "emit" | "ask" => put(parse(arg)),
            "exit" => std::process::exit(arg.parse().expect("a code")),
            other => panic!("unknown step {other}"),
        }
    }
    for line in stdin.map_while(Result::ok) {
        log(&line);
    }
    std::process::exit(0);
}

pub fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

// Script pieces.

pub fn init(capabilities: &str) -> String {
    format!(
        "expect initialize\nreply {{\"protocolVersion\":1,\"agentCapabilities\":{capabilities},\"agentInfo\":{{\"name\":\"fake\",\"version\":\"1.2.3\"}}}}\n"
    )
}

pub const LOAD: &str = r#"{"loadSession":true}"#;

/// What a Vibe session of this version answers: three modes, the model and
/// the thinking option, labelled with ACP's categories.
pub fn vibe_session(id: &str, mode: &str) -> String {
    format!(
        r#"{{"sessionId":"{id}","modes":{{"currentModeId":"{mode}","availableModes":[{{"id":"ask","name":"Ask"}},{{"id":"accept-edits","name":"Accept Edits"}},{{"id":"auto-approve","name":"Auto Approve"}}]}},"configOptions":[{{"id":"model","category":"model","type":"select","currentValue":"m1","options":[{{"value":"m1","name":"M1"}},{{"value":"m2","name":"M2"}}]}},{{"id":"thinking","category":"thought_level","type":"select","currentValue":"low","options":[{{"value":"low","name":"Low"}},{{"value":"high","name":"High"}}]}}]}}"#
    )
}

pub fn discovery(session: &str) -> String {
    format!("{}expect session/new\nreply {session}\n", init(LOAD))
}

pub fn update(update: &Value) -> String {
    format!(
        "emit {}\n",
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-1","update":update}})
    )
}

pub fn text(chunk: &str) -> String {
    update(&json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":chunk}}))
}

pub const END_TURN: &str = "reply {\"stopReason\":\"end_turn\"}\n";

/// Writes a program `sh` can run. `sh` writes it, not this process: a file
/// this process has open for writing is open as well in every child another
/// test thread forks meanwhile, and running it then fails with "Text file
/// busy".
pub fn write_program(path: &std::path::Path, text: &str) {
    use std::io::Write as _;
    let mut sh = std::process::Command::new("sh")
        .args(["-c", r#"cat > "$0" && chmod 755 "$0""#])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = sh.stdin.take().unwrap();
    stdin.write_all(text.as_bytes()).unwrap();
    drop(stdin);
    assert!(sh.wait().unwrap().success(), "sh wrote {}", path.display());
}

pub struct Rig {
    pub dir: TempDir,
    pub driver: Arc<dyn HarnessDriver>,
}

pub struct RigSpec<'a> {
    /// The wrapper's file name, which picks the agent's profile.
    pub binary: &'a str,
    pub args: &'a [&'a str],
    pub scripts: Vec<String>,
    pub env: Vec<(&'a str, &'a str)>,
    pub home: Option<&'a str>,
}

impl RigSpec<'_> {
    pub fn vibe(scripts: Vec<String>) -> Self {
        Self {
            binary: "vibe-acp",
            args: &[],
            scripts,
            env: vec![],
            home: None,
        }
    }

    pub fn other(scripts: Vec<String>) -> Self {
        Self {
            binary: "goose",
            args: &["acp"],
            ..Self::vibe(scripts)
        }
    }

    pub async fn build(self) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join(self.binary);
        write_program(&wrapper, WRAPPER);
        for (n, script) in self.scripts.iter().enumerate() {
            std::fs::write(dir.path().join(format!("script.{}", n + 1)), script).unwrap();
        }
        let last = self.scripts.last().cloned().unwrap_or_default();
        std::fs::write(dir.path().join("script.last"), last).unwrap();
        let exe = std::env::current_exe().unwrap();
        let path = |name: &str| dir.path().join(name).into_os_string();
        let mut inherited: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("BOTD_STANDIN_DIR".into(), dir.path().into()),
            (LOG_ENV.into(), path("received.jsonl")),
            ("BOTD_STANDIN_EXE".into(), exe.into_os_string()),
            // What a parent Claude Code session exports.
            ("CLAUDECODE".into(), "1".into()),
            ("CLAUDE_CODE_SESSION_ID".into(), "parent".into()),
        ];
        inherited.extend(
            self.env
                .iter()
                .map(|(n, v)| (OsString::from(*n), OsString::from(*v))),
        );
        let ledger = ProcessLedger::open(&dir.path().join("ledger"), ServerInstanceId::random())
            .expect("ledger");
        let driver = botd_harness_acp::driver(
            ProfileId("agent".to_owned()),
            Settings {
                program: wrapper,
                args: self.args.iter().map(OsString::from).collect(),
                env: Environment {
                    inherited,
                    configured: Vec::new(),
                },
                home: self.home.map(PathBuf::from),
            },
            ledger,
        )
        .await
        .expect("a driver");
        Rig { dir, driver }
    }
}

impl Rig {
    pub async fn open(&self) -> Session {
        self.open_as(false).await.expect("opens")
    }

    pub async fn open_as(&self, trusted: bool) -> Result<Session, HarnessError> {
        self.open_with(trusted, None).await
    }

    pub async fn open_with(
        &self,
        trusted: bool,
        tools: Option<ToolEndpoint>,
    ) -> Result<Session, HarnessError> {
        self.open_skilled(trusted, tools, Vec::new()).await
    }

    pub async fn open_skilled(
        &self,
        trusted: bool,
        tools: Option<ToolEndpoint>,
        skills: Vec<Skill>,
    ) -> Result<Session, HarnessError> {
        self.driver
            .open_session(OpenSession {
                cwd: self.dir.path().to_owned(),
                thread: THREAD,
                trusted,
                tools,
                skills,
            })
            .await
    }

    /// What the stand-in read on stdin, one JSON value per line.
    pub fn received(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("received.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(parse)
            .collect()
    }

    /// The environment of the n-th start of the agent.
    pub fn env_of(&self, n: usize) -> BTreeMap<String, String> {
        std::fs::read_to_string(self.dir.path().join(format!("env.{n}")))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    pub fn args_of(&self, n: usize) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join(format!("args.{n}")))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

pub const THREAD: ThreadId = ThreadId::from_u128(7);
pub const TURN: TurnId = TurnId::from_u128(1);

pub fn model(name: &str) -> ModelSelection {
    ModelSelection {
        model: ModelId(name.to_owned()),
        options: BTreeMap::new(),
    }
}

pub fn ensure(mode: PermissionMode, resume: Option<&str>) -> EnsureThread {
    EnsureThread {
        thread: THREAD,
        model: model("default"),
        permission_mode: mode,
        tools: Tools::all(),
        resume: resume.map(|r| NativeThreadRef(r.to_owned())),
    }
}

pub fn turn(mode: PermissionMode, message: &str) -> TurnInput {
    TurnInput {
        thread: THREAD,
        turn: TURN,
        message: UserMessage {
            text: message.to_owned(),
            attachments: vec![],
        },
        model: model("default"),
        permission_mode: mode,
    }
}

/// Takes events until one matches, and returns all of them but statuses.
pub async fn until(
    events: &mut mpsc::Receiver<HarnessEvent>,
    done: impl Fn(&HarnessEvent) -> bool,
) -> Vec<HarnessEvent> {
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            if matches!(event, HarnessEvent::Status(_)) {
                continue;
            }
            let last = done(&event);
            seen.push(event);
            if last {
                return;
            }
        }
        panic!("the channel ended first: {seen:?}");
    })
    .await
    .unwrap_or_else(|_| panic!("timed out; saw {seen:?}"));
    seen
}

pub fn turn_ended(e: &HarnessEvent) -> bool {
    matches!(e, HarnessEvent::TurnEnded { .. })
}

pub const ASK: PermissionMode = PermissionMode::ApprovalRequired;
