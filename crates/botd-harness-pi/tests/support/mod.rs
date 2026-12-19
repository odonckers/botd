//! The adapter driving a stand-in pi that plays a script, as a real child
//! process in the ledger, through the harness traits.
//!
//! The stand-in is this test binary: [`standin`] plays the script named in
//! its environment when a wrapper script starts it in place of pi. Each start
//! of the wrapper plays the next script of the rig, and records the
//! environment and arguments it was started with. The real pi is checked by
//! hand, not here: it answers a turn only with a model behind it.
//!
//! Script steps, one per line:
//! - `expect <type>` reads a line and requires that command type. Its id
//!   becomes the one `reply` and `replyerr` answer.
//! - `reply <json>` answers with that data, `replyerr <message>` refuses.
//! - `emit <json>` writes a record, and `replyraw <json>` a response to the
//!   expected command with those fields merged in.
//! - `stderr <text>` writes a line to the error output.
//! - `expectraw` reads a line that is no command, such as an extension reply.
//! - `sleep <ms>` waits, `exit <code>` ends the process; a script that runs
//!   out waits for the end of its input, as pi does.

#![allow(
    dead_code,
    unused_imports,
    reason = "each test binary uses part of the support"
)]

pub use std::collections::BTreeMap;
pub use std::ffi::OsString;
pub use std::io::{BufRead as _, Write as _};
pub use std::os::unix::fs::PermissionsExt as _;
pub use std::path::PathBuf;
pub use std::sync::Arc;
pub use std::time::Duration;

pub use botd_harness::domain::{
    ClosedStatus, DeltaChannel, Enforcement, Feature, FileChangeKind, HarnessContent, ItemResult,
    ModelId, ModelSelection, NativeThreadRef, PermissionMode, ProfileId, RequestAnswer, RequestId,
    Steering, ThreadId, ToolKind, Tools, TurnId, TurnOutcome, UserMessage,
};
pub use botd_harness::{
    EnsureThread, Environment, ForkThread, HarnessDriver, HarnessError, HarnessEvent, OpenSession,
    Probe, ProcessLedger, RollbackTarget, ServerInstanceId, Session, Skill, SteerInput,
    ThreadDisposition, ToolEndpoint, TurnInput,
};
pub use botd_harness_pi::Settings;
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
if [ "$1" = "--version" ]; then
  case "$(cat "$script")" in exit*) exit 1 ;; esac
  cat "$script"
  exit 0
fi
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
    let mut command = String::new();
    let mut line_out = |text: &str| {
        writeln!(stdout, "{text}").expect("stdout writes");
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
                if value["type"].as_str() != Some(arg) {
                    eprintln!("stand-in expected {arg}, got {line}");
                    std::process::exit(3);
                }
                id = value["id"].clone();
                arg.clone_into(&mut command);
            }
            "expectraw" => log(&stdin.next().expect("a line").expect("stdin reads")),
            "reply" => line_out(
                &json!({
                    "id": id, "type": "response", "command": command, "success": true,
                    "data": if arg.is_empty() { Value::Null } else { parse(arg) },
                })
                .to_string(),
            ),
            "replyerr" => line_out(
                &json!({
                    "id": id, "type": "response", "command": command, "success": false,
                    "error": arg,
                })
                .to_string(),
            ),
            "emit" => line_out(&parse(arg).to_string()),
            "replyraw" => {
                let mut record = json!({"id": id, "type": "response", "command": command});
                record
                    .as_object_mut()
                    .expect("an object")
                    .extend(parse(arg).as_object().expect("an object").clone());
                line_out(&record.to_string());
            }
            "stderr" => eprintln!("{arg}"),
            "sleep" => std::thread::sleep(Duration::from_millis(arg.parse().expect("ms"))),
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

/// What pi answers when a session starts: its state, then its models.
pub fn start(id: &str) -> String {
    format!(
        "expect get_state\nreply {{\"sessionId\":\"{id}\",\"sessionFile\":\"/x/{id}.jsonl\"}}\n\
         expect get_available_models\nreply {{\"models\":[{{\"id\":\"m1\",\"provider\":\"mock\"}},{{\"id\":\"m2\",\"provider\":\"mock\"}},{{\"id\":\"shared\",\"provider\":\"a\"}},{{\"id\":\"shared\",\"provider\":\"b\"}}]}}\n"
    )
}

pub fn emit(value: &Value) -> String {
    format!("emit {value}\n")
}

pub fn assistant(content: &Value, stop: &str, usage: &Value) -> Value {
    json!({"role":"assistant","content":content,"stopReason":stop,"usage":usage})
}

pub fn usage(input: u64, output: u64) -> Value {
    json!({"input":input,"output":output,"cacheRead":3,"cacheWrite":2,"totalTokens":0})
}

/// A whole run that answers `chunks` in one assistant message.
pub fn run(chunks: &[&str]) -> String {
    let mut script = emit(&json!({"type":"agent_start"}));
    script += &emit(&json!({"type":"message_start","message":{"role":"user","content":"hi"}}));
    script += &emit(&json!({"type":"message_end","message":{"role":"user","content":"hi"}}));
    script += &emit(&json!({"type":"message_start","message":{"role":"assistant","content":[]}}));
    for chunk in chunks {
        script += &emit(&json!({"type":"message_update","assistantMessageEvent":
            {"type":"text_delta","contentIndex":0,"delta":chunk}}));
    }
    let text = chunks.concat();
    script += &emit(&json!({"type":"message_end","message":
        assistant(&json!([{"type":"text","text":text}]), "stop", &usage(10, 5))}));
    script += &emit(&json!({"type":"agent_end","messages":[]}));
    script + &settled(false)
}

pub fn settled(aborted: bool) -> String {
    emit(&json!({"type":"agent_settled","aborted":aborted}))
}

pub const PROMPT_STARTED: &str = "expect prompt\nreply {\"disposition\":\"started\"}\n";

pub struct Rig {
    pub dir: TempDir,
    pub driver: Arc<dyn HarnessDriver>,
}

pub struct RigSpec<'a> {
    pub scripts: Vec<String>,
    pub env: Vec<(&'a str, &'a str)>,
    pub configured: Vec<(&'a str, &'a str)>,
    pub home: Option<&'a str>,
}

impl RigSpec<'_> {
    pub fn new(scripts: Vec<String>) -> Self {
        Self {
            scripts,
            env: vec![],
            configured: vec![],
            home: None,
        }
    }

    pub fn build(self) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("pi");
        std::fs::write(&wrapper, WRAPPER).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        for (n, script) in self.scripts.iter().enumerate() {
            std::fs::write(dir.path().join(format!("script.{}", n + 1)), script).unwrap();
        }
        let last = self.scripts.last().cloned().unwrap_or_default();
        std::fs::write(dir.path().join("script.last"), last).unwrap();
        let exe = std::env::current_exe().unwrap();
        let path = |name: &str| dir.path().join(name).into_os_string();
        let pairs = |list: &[(&str, &str)]| -> Vec<(OsString, OsString)> {
            list.iter()
                .map(|(n, v)| (OsString::from(*n), OsString::from(*v)))
                .collect()
        };
        let mut inherited: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("BOTD_STANDIN_DIR".into(), dir.path().into()),
            (LOG_ENV.into(), path("received.jsonl")),
            ("BOTD_STANDIN_EXE".into(), exe.into_os_string()),
            // What a parent Claude Code session exports, and what a parent
            // pi marks its children with.
            ("CLAUDECODE".into(), "1".into()),
            ("PI_CODING_AGENT".into(), "true".into()),
        ];
        inherited.extend(pairs(&self.env));
        let ledger = ProcessLedger::open(&dir.path().join("ledger"), ServerInstanceId::random())
            .expect("ledger");
        let driver = botd_harness_pi::driver(
            ProfileId("pi".to_owned()),
            Settings {
                program: wrapper,
                env: Environment {
                    inherited,
                    configured: pairs(&self.configured),
                },
                home: self.home.map(PathBuf::from),
                data_dir: dir.path().join("data"),
            },
            ledger,
        );
        Rig { dir, driver }
    }
}

impl Rig {
    pub async fn open(&self) -> Session {
        self.open_with(false, None).await
    }

    pub async fn open_with(&self, trusted: bool, tools: Option<ToolEndpoint>) -> Session {
        self.open_skilled(trusted, tools, Vec::new()).await
    }

    pub async fn open_skilled(
        &self,
        trusted: bool,
        tools: Option<ToolEndpoint>,
        skills: Vec<Skill>,
    ) -> Session {
        self.driver
            .open_session(OpenSession {
                cwd: self.dir.path().to_owned(),
                thread: THREAD,
                trusted,
                tools,
                skills,
            })
            .await
            .expect("opens")
    }

    /// What the stand-in read on stdin, one JSON value per line.
    pub fn received(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("received.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(parse)
            .collect()
    }

    /// The commands of one type the stand-in read.
    pub fn commands(&self, kind: &str) -> Vec<Value> {
        self.received()
            .into_iter()
            .filter(|v| v["type"] == kind)
            .collect()
    }

    /// The environment of the n-th start of pi.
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
pub const FULL: PermissionMode = PermissionMode::FullAccess;

pub fn model(name: &str) -> ModelSelection {
    ModelSelection {
        model: ModelId(name.to_owned()),
        options: BTreeMap::new(),
    }
}

pub fn ensure(resume: Option<&str>) -> EnsureThread {
    EnsureThread {
        thread: THREAD,
        model: model("default"),
        permission_mode: FULL,
        tools: Tools::all(),
        resume: resume.map(|r| NativeThreadRef(r.to_owned())),
    }
}

pub fn turn(message: &str) -> TurnInput {
    TurnInput {
        thread: THREAD,
        turn: TURN,
        message: UserMessage {
            text: message.to_owned(),
            attachments: vec![],
        },
        model: model("default"),
        permission_mode: FULL,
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

pub fn ended(events: &[HarnessEvent]) -> (&TurnOutcome, ThreadDisposition) {
    match events.last() {
        Some(HarnessEvent::TurnEnded {
            outcome,
            disposition,
            ..
        }) => (outcome, *disposition),
        other => panic!("no end: {other:?}"),
    }
}

/// Opens a session and starts the thread.
pub async fn started(rig: &Rig) -> Session {
    let session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session
}

pub fn failure(error: HarnessError) -> String {
    match error {
        HarnessError::Failed(why) => why,
        other => panic!("not a failure: {other:?}"),
    }
}
