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

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_harness::domain::{
    Enforcement, Feature, HarnessContent, ModelId, ModelSelection, NativeThreadRef, PermissionMode,
    ProfileId, RequestAnswer, RequestDetails, ThreadId, ToolKind, Tools, TurnId, TurnOutcome,
    UserMessage,
};
use botd_harness::{
    EnsureThread, Environment, HarnessDriver, HarnessError, HarnessEvent, OpenSession, Probe,
    ProcessLedger, ServerInstanceId, Session, Skill, ThreadDisposition, ToolEndpoint, TurnInput,
};
use botd_harness_acp::Settings;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::mpsc;

const SCRIPT_ENV: &str = "BOTD_STANDIN_SCRIPT";
const LOG_ENV: &str = "BOTD_STANDIN_LOG";
const WAIT: Duration = Duration::from_secs(20);

const WRAPPER: &str = r#"#!/bin/sh
d="$BOTD_STANDIN_DIR"
n=$(cat "$d/count" 2>/dev/null || echo 0)
n=$((n + 1))
echo "$n" > "$d/count"
env > "$d/env.$n"
printf '%s\n' "$@" > "$d/args.$n"
script="$d/script.$n"
[ -f "$script" ] || script="$d/script.last"
BOTD_STANDIN_SCRIPT="$script" exec "$BOTD_STANDIN_EXE" --exact standin --nocapture --test-threads=1
"#;

/// The stand-in's entry. A no-op in an ordinary test run.
#[test]
fn standin() {
    if let Ok(script) = std::env::var(SCRIPT_ENV) {
        play(&script);
    }
}

fn play(script: &str) -> ! {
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

fn parse(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"))
}

// Script pieces.

fn init(capabilities: &str) -> String {
    format!(
        "expect initialize\nreply {{\"protocolVersion\":1,\"agentCapabilities\":{capabilities},\"agentInfo\":{{\"name\":\"fake\",\"version\":\"1.2.3\"}}}}\n"
    )
}

const LOAD: &str = r#"{"loadSession":true}"#;

/// What a Vibe session of this version answers: three modes, the model and
/// the thinking option, labelled with ACP's categories.
fn vibe_session(id: &str, mode: &str) -> String {
    format!(
        r#"{{"sessionId":"{id}","modes":{{"currentModeId":"{mode}","availableModes":[{{"id":"ask","name":"Ask"}},{{"id":"accept-edits","name":"Accept Edits"}},{{"id":"auto-approve","name":"Auto Approve"}}]}},"configOptions":[{{"id":"model","category":"model","type":"select","currentValue":"m1","options":[{{"value":"m1","name":"M1"}},{{"value":"m2","name":"M2"}}]}},{{"id":"thinking","category":"thought_level","type":"select","currentValue":"low","options":[{{"value":"low","name":"Low"}},{{"value":"high","name":"High"}}]}}]}}"#
    )
}

fn discovery(session: &str) -> String {
    format!("{}expect session/new\nreply {session}\n", init(LOAD))
}

fn update(update: &Value) -> String {
    format!(
        "emit {}\n",
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-1","update":update}})
    )
}

fn text(chunk: &str) -> String {
    update(&json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":chunk}}))
}

const END_TURN: &str = "reply {\"stopReason\":\"end_turn\"}\n";

/// Writes a program `sh` can run. `sh` writes it, not this process: a file
/// this process has open for writing is open as well in every child another
/// test thread forks meanwhile, and running it then fails with "Text file
/// busy".
fn write_program(path: &std::path::Path, text: &str) {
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

struct Rig {
    dir: TempDir,
    driver: Arc<dyn HarnessDriver>,
}

struct RigSpec<'a> {
    /// The wrapper's file name, which picks the agent's profile.
    binary: &'a str,
    args: &'a [&'a str],
    scripts: Vec<String>,
    env: Vec<(&'a str, &'a str)>,
    home: Option<&'a str>,
}

impl RigSpec<'_> {
    fn vibe(scripts: Vec<String>) -> Self {
        Self {
            binary: "vibe-acp",
            args: &[],
            scripts,
            env: vec![],
            home: None,
        }
    }

    fn other(scripts: Vec<String>) -> Self {
        Self {
            binary: "goose",
            args: &["acp"],
            ..Self::vibe(scripts)
        }
    }

    async fn build(self) -> Rig {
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
    async fn open(&self) -> Session {
        self.open_as(false).await.expect("opens")
    }

    async fn open_as(&self, trusted: bool) -> Result<Session, HarnessError> {
        self.open_with(trusted, None).await
    }

    async fn open_with(
        &self,
        trusted: bool,
        tools: Option<ToolEndpoint>,
    ) -> Result<Session, HarnessError> {
        self.open_skilled(trusted, tools, Vec::new()).await
    }

    async fn open_skilled(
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
    fn received(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("received.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(parse)
            .collect()
    }

    /// The environment of the n-th start of the agent.
    fn env_of(&self, n: usize) -> BTreeMap<String, String> {
        std::fs::read_to_string(self.dir.path().join(format!("env.{n}")))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    fn args_of(&self, n: usize) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join(format!("args.{n}")))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

const THREAD: ThreadId = ThreadId::from_u128(7);
const TURN: TurnId = TurnId::from_u128(1);

fn model(name: &str) -> ModelSelection {
    ModelSelection {
        model: ModelId(name.to_owned()),
        options: BTreeMap::new(),
    }
}

fn ensure(mode: PermissionMode, resume: Option<&str>) -> EnsureThread {
    EnsureThread {
        thread: THREAD,
        model: model("default"),
        permission_mode: mode,
        tools: Tools::all(),
        resume: resume.map(|r| NativeThreadRef(r.to_owned())),
    }
}

fn turn(mode: PermissionMode, message: &str) -> TurnInput {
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
async fn until(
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

fn turn_ended(e: &HarnessEvent) -> bool {
    matches!(e, HarnessEvent::TurnEnded { .. })
}

const ASK: PermissionMode = PermissionMode::ApprovalRequired;

#[tokio::test]
async fn probe_says_ready_signed_out_or_not_installed() {
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    assert_eq!(
        rig.driver.probe().await,
        Probe::Ready {
            version: "1.2.3".to_owned()
        }
    );

    let signed_out = format!(
        "{}expect session/new\nreplyerr -32000 Sign in to Mistral\n",
        init(LOAD)
    );
    let rig = RigSpec::vibe(vec![signed_out]).build().await;
    assert_eq!(
        rig.driver.probe().await,
        Probe::SignInRequired {
            version: "1.2.3".to_owned()
        }
    );
    // Not signed in, no session was seen, so no mode is known to exist.
    assert!(rig.driver.capabilities().permission_modes.is_empty());

    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    std::fs::remove_file(rig.dir.path().join("vibe-acp")).unwrap();
    assert_eq!(rig.driver.probe().await, Probe::NotInstalled);
}

#[tokio::test]
async fn capabilities_come_from_what_the_agent_says() {
    // Vibe lists three of its four modes: `smart-approve` is hidden.
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    let caps = rig.driver.capabilities();
    assert_eq!(
        caps.permission_modes.iter().copied().collect::<Vec<_>>(),
        [
            PermissionMode::ApprovalRequired,
            PermissionMode::AutoAcceptEdits,
            PermissionMode::FullAccess
        ]
    );
    assert_eq!(caps.enforcement, Enforcement::Native);
    for feature in [
        Feature::Resume,
        Feature::Interrupt,
        Feature::LiveModelSwitch,
        Feature::LivePermissionModeSwitch,
        Feature::CommandApproval,
    ] {
        assert!(caps.has(feature), "{feature:?}");
    }
    for feature in [Feature::Rollback, Feature::Fork, Feature::Compact] {
        assert!(!caps.has(feature), "{feature:?}");
    }

    // An agent with no modes asks before it acts; one with modes botd
    // cannot name offers botd nothing to select.
    let plain = format!(
        "{}expect session/new\nreply {{\"sessionId\":\"s\"}}\n",
        init("{}")
    );
    let rig = RigSpec::other(vec![plain]).build().await;
    let caps = rig.driver.capabilities();
    assert_eq!(
        caps.permission_modes.iter().copied().collect::<Vec<_>>(),
        [PermissionMode::ApprovalRequired]
    );
    assert_eq!(caps.enforcement, Enforcement::ClientBoundary);
    assert!(!caps.has(Feature::Resume));
    assert!(!caps.has(Feature::CommandApproval));
    assert_eq!(rig.args_of(1), ["acp"]);

    let modal = discovery(&vibe_session("s", "ask"));
    let rig = RigSpec::other(vec![modal]).build().await;
    assert!(rig.driver.capabilities().permission_modes.is_empty());
}

#[tokio::test]
async fn a_turn_streams_text_and_tool_calls_and_ends() {
    let session = format!(
        "{}{}{}{}{}{}{}",
        init(LOAD),
        format_args!(
            "expect session/new\nreply {}\n",
            vibe_session("sess-1", "ask")
        ),
        "expect session/prompt\n",
        text("Hello "),
        text("world"),
        update(
            &json!({"sessionUpdate":"tool_call","toolCallId":"t1","title":"cargo test","kind":"execute","status":"in_progress","rawInput":{"command":"cargo test"}})
        ),
        update(
            &json!({"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","content":[{"type":"content","content":{"type":"text","text":"ok"}}]})
        ),
    ) + END_TURN;
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    let native = runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    assert_eq!(native, NativeThreadRef("sess-1".to_owned()));
    runtime.start_turn(turn(ASK, "hi")).await.unwrap();
    let seen = until(&mut events, turn_ended).await;

    let contents: Vec<&HarnessContent> = seen
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Item { content, .. } => Some(content),
            _ => None,
        })
        .collect();
    assert_eq!(
        contents,
        [
            &HarnessContent::AssistantMessage {
                text: "Hello world".to_owned()
            },
            &HarnessContent::Command {
                command: "cargo test".to_owned()
            }
        ]
    );
    assert!(matches!(
        seen.first(),
        Some(HarnessEvent::TurnStarted { .. })
    ));
    assert!(
        seen.iter()
            .any(|e| matches!(e, HarnessEvent::ItemClosed { .. }))
    );
    assert!(matches!(
        seen.last(),
        Some(HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Completed,
            disposition: ThreadDisposition::Reusable,
            ..
        })
    ));
    // The prompt carried the user's text as ACP says.
    let prompt = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/prompt")
        .unwrap();
    assert_eq!(prompt["params"]["sessionId"], "sess-1");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "hi");
    runtime.close().await;
}

#[tokio::test]
async fn a_permission_request_round_trips_with_the_agents_option_ids() {
    let ask = json!({"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{
        "sessionId":"sess-1",
        "toolCall":{"toolCallId":"t1","title":"rm -rf target","kind":"execute"},
        "options":[
            {"optionId":"allow_once","name":"Allow once","kind":"allow_once"},
            {"optionId":"allow_session_exact","name":"Allow for this session","kind":"allow_always"},
            {"optionId":"reject_once","name":"Deny","kind":"reject_once"}]}});
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\nask {ask}\nexpectreply\n{END_TURN}",
        init(LOAD),
        vibe_session("sess-1", "ask"),
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "clean")).await.unwrap();
    let seen = until(&mut events, |e| {
        matches!(e, HarnessEvent::RequestOpened { .. })
    })
    .await;
    let Some(HarnessEvent::RequestOpened {
        request, details, ..
    }) = seen.last().cloned()
    else {
        panic!("{seen:?}");
    };
    let RequestDetails::Approval {
        options, summary, ..
    } = &details
    else {
        panic!("{details:?}");
    };
    assert_eq!(summary, "rm -rf target");
    assert_eq!(
        options.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
        ["allow_once", "allow_session_exact", "reject_once"]
    );
    // An option the agent did not offer is refused.
    let bad = runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "yes".to_owned(),
            },
        )
        .await;
    assert!(matches!(bad, Err(HarnessError::Failed(_))));
    runtime
        .answer(
            THREAD,
            request,
            RequestAnswer::Choose {
                option: "allow_session_exact".to_owned(),
            },
        )
        .await
        .unwrap();
    until(&mut events, turn_ended).await;
    let answer = rig
        .received()
        .into_iter()
        .find(|m| m["id"] == 900)
        .expect("the agent got an answer");
    assert_eq!(
        answer["result"],
        json!({"outcome":{"outcome":"selected","optionId":"allow_session_exact"}})
    );
    runtime.close().await;
}

#[tokio::test]
async fn an_interrupt_cancels_the_prompt_and_the_turn_ends_interrupted() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\n{}expect session/cancel\nreply {{\"stopReason\":\"cancelled\"}}\n",
        init(LOAD),
        vibe_session("sess-1", "ask"),
        text("working"),
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "long")).await.unwrap();
    until(&mut events, |e| matches!(e, HarnessEvent::Delta(_))).await;
    runtime
        .interrupt(THREAD, TURN, Duration::from_secs(10))
        .await
        .unwrap();
    let seen = until(&mut events, turn_ended).await;
    assert!(matches!(
        seen.last(),
        Some(HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Interrupted,
            ..
        })
    ));
    let cancel = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/cancel")
        .unwrap();
    assert_eq!(cancel["params"]["sessionId"], "sess-1");
    assert!(cancel["id"].is_null(), "a cancel is a notification");
    runtime.close().await;
}

#[tokio::test]
async fn a_thread_resumes_with_session_load_and_the_recorded_id() {
    let session = format!(
        "{}expect session/load\nreply {{\"modes\":{{\"currentModeId\":\"ask\",\"availableModes\":[{{\"id\":\"ask\",\"name\":\"Ask\"}}]}}}}\n",
        init(LOAD)
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open().await;
    let native = runtime
        .ensure_thread(ensure(ASK, Some("sess-old")))
        .await
        .unwrap();
    assert_eq!(native, NativeThreadRef("sess-old".to_owned()));
    let load = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/load")
        .unwrap();
    assert_eq!(load["params"]["sessionId"], "sess-old");
    // Only the discovery opened a new session.
    let news = rig
        .received()
        .iter()
        .filter(|m| m["method"] == "session/new")
        .count();
    assert_eq!(news, 1);
    runtime.close().await;

    // An agent that only has `session/resume` is resumed with that.
    let caps = r#"{"loadSession":true,"sessionCapabilities":{"resume":{}}}"#;
    let session = format!("{}expect session/resume\nreply {{}}\n", init(caps));
    let rig = RigSpec::other(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open().await;
    runtime
        .ensure_thread(ensure(ASK, Some("sess-old")))
        .await
        .unwrap();
    assert!(
        rig.received()
            .iter()
            .any(|m| m["method"] == "session/resume")
    );
}

#[tokio::test]
async fn a_tool_limit_is_refused_for_an_agent_botd_cannot_limit() {
    let plain = format!(
        "{}expect session/new\nreply {{\"sessionId\":\"s\"}}\n",
        init(LOAD)
    );
    let rig = RigSpec::other(vec![plain]).build().await;
    let Session { runtime, .. } = rig.open().await;
    let mut request = ensure(ASK, None);
    request.tools = [ToolKind::Read].into_iter().collect();
    let error = runtime.ensure_thread(request).await.unwrap_err();
    let HarnessError::Failed(why) = error else {
        panic!("{error:?}");
    };
    assert!(why.contains("cannot limit"), "{why}");
    // Only the discovery started the agent.
    assert!(!rig.dir.path().join("env.2").exists());
}

#[tokio::test]
async fn the_vibe_entry_sets_its_modes_tools_telemetry_and_home() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/set_mode\nreply {{}}\n",
        init(LOAD),
        vibe_session("sess-1", "ask"),
    );
    let mut spec = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session]);
    // The user's own `VIBE_ENABLE_TELEMETRY=true` cannot win.
    spec.env = vec![
        ("VIBE_ENABLE_TELEMETRY", "true"),
        ("VIBE_ENABLED_TOOLS", "[]"),
    ];
    spec.home = Some("/home/me/.vibe-work");
    let rig = spec.build().await;
    let Session { runtime, .. } = rig.open().await;
    let mut request = ensure(PermissionMode::AutoAcceptEdits, None);
    request.tools = [ToolKind::Read, ToolKind::Shell].into_iter().collect();
    runtime.ensure_thread(request).await.unwrap();

    // The discovery and the session both ran with the profile's variables.
    for n in [1, 2] {
        let env = rig.env_of(n);
        assert_eq!(env["VIBE_ENABLE_TELEMETRY"], "false", "start {n}");
        assert_eq!(env["VIBE_HOME"], "/home/me/.vibe-work", "start {n}");
        assert!(!env.contains_key("CLAUDECODE"), "start {n}");
        assert!(!env.contains_key("CLAUDE_CODE_SESSION_ID"), "start {n}");
    }
    let limit: Vec<String> = serde_json::from_str(&rig.env_of(2)["VIBE_ENABLED_TOOLS"]).unwrap();
    assert_eq!(limit, ["read_file", "grep", "bash"]);
    // The discovery had no tool limit.
    assert_eq!(rig.env_of(1)["VIBE_ENABLED_TOOLS"], "[]");
    // The mode is Vibe's own id for botd's.
    let set = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/set_mode")
        .unwrap();
    assert_eq!(
        set["params"],
        json!({"sessionId":"sess-1","modeId":"accept-edits"})
    );
    runtime.close().await;
}

#[tokio::test]
async fn calls_the_agent_lacks_are_declined_or_unsupported() {
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))])
        .build()
        .await;
    let Session { runtime, .. } = rig.open().await;
    let steer = runtime
        .steer(botd_harness::SteerInput {
            thread: THREAD,
            turn: TURN,
            message: UserMessage {
                text: "more".to_owned(),
                attachments: vec![],
            },
        })
        .await;
    assert_eq!(steer, Err(HarnessError::SteerDeclined));
    assert_eq!(
        runtime.compact(THREAD).await,
        Err(HarnessError::Unsupported)
    );
    assert_eq!(
        runtime
            .rollback(THREAD, botd_harness::RollbackTarget::ThreadStart)
            .await,
        Err(HarnessError::Unsupported)
    );
    runtime.close().await;
}

#[tokio::test]
async fn a_signed_out_agent_fails_the_thread_with_sign_in_required() {
    let signed_out = format!(
        "{}expect session/new\nreplyerr -32000 Sign in to Mistral\n",
        init(LOAD)
    );
    let rig = RigSpec::vibe(vec![signed_out]).build().await;
    let Session { runtime, events } = rig.open().await;
    let error = runtime.ensure_thread(ensure(ASK, None)).await.unwrap_err();
    assert_eq!(error, HarnessError::SignInRequired);
    runtime.close().await;
    drop(events);
}

fn limited(kinds: &[ToolKind]) -> EnsureThread {
    let mut request = ensure(ASK, None);
    request.tools = kinds.iter().copied().collect();
    request
}

fn failure(error: HarnessError) -> String {
    let HarnessError::Failed(why) = error else {
        panic!("{error:?}");
    };
    why
}

/// An agent profile file of Vibe's outranks the environment, so a limit botd
/// passes there would be silently ignored. The thread is refused instead.
#[tokio::test]
async fn a_tool_limit_is_refused_when_an_agent_file_sets_the_tools() {
    let home = tempfile::tempdir().unwrap();
    let mut spec = RigSpec::vibe(vec![
        discovery(&vibe_session("s", "ask")),
        discovery(&vibe_session("sess-1", "ask")),
    ]);
    spec.home = Some(home.path().to_str().unwrap());
    let rig = spec.build().await;
    let user_agents = home.path().join("agents");
    let project_agents = rig.dir.path().join(".vibe/agents");
    std::fs::create_dir_all(&user_agents).unwrap();
    std::fs::create_dir_all(&project_agents).unwrap();

    // Files that set no tools, or that Vibe cannot load, do not matter.
    std::fs::write(user_agents.join("ask.toml"), "description = \"x\"\n").unwrap();
    std::fs::write(user_agents.join("broken.toml"), "enabled_tools = [").unwrap();
    std::fs::write(user_agents.join("notes.txt"), "enabled_tools = []").unwrap();
    let Session { runtime, .. } = rig.open().await;
    runtime
        .ensure_thread(limited(&[ToolKind::Read]))
        .await
        .unwrap();
    runtime.close().await;

    for (dir, file, body) in [
        (&user_agents, "ask.toml", "enabled_tools = [\"bash\"]\n"),
        (
            &project_agents,
            "review.toml",
            "disabled_tools = [\"grep\"]\n",
        ),
    ] {
        std::fs::write(dir.join(file), body).unwrap();
        let Session { runtime, events } = rig.open().await;
        let why = failure(
            runtime
                .ensure_thread(limited(&[ToolKind::Read]))
                .await
                .unwrap_err(),
        );
        assert!(why.contains("ignore botd's tool limit"), "{why}");
        assert!(why.contains(file), "{why}");
        runtime.close().await;
        drop(events);
        std::fs::remove_file(dir.join(file)).unwrap();
    }
    // Only the discovery and the one clean start ran the agent.
    assert!(!rig.dir.path().join("env.3").exists());

    // A thread with every tool has no limit to undo.
    std::fs::write(user_agents.join("ask.toml"), "enabled_tools = [\"bash\"]\n").unwrap();
    let Session { runtime, .. } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.close().await;
}

/// Vibe loads a project's config from a folder its own trust store trusts,
/// whatever botd decided. botd says untrusted: the session is refused.
#[tokio::test]
async fn a_project_vibe_trusts_but_botd_does_not_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let mut spec = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask"))]);
    spec.home = Some(home.path().to_str().unwrap());
    let rig = spec.build().await;
    let store = home.path().join("trusted_folders.toml");
    let project = rig.dir.path().canonicalize().unwrap();
    let parent = project.parent().unwrap();
    let write = |trusted: &[&std::path::Path], untrusted: &[&std::path::Path]| {
        let list = |paths: &[&std::path::Path]| {
            paths
                .iter()
                .map(|p| format!("{:?}", p.to_str().unwrap()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        std::fs::write(
            &store,
            format!(
                "trusted = [{}]\nuntrusted = [{}]\n",
                list(trusted),
                list(untrusted)
            ),
        )
        .unwrap();
    };

    // No store: nothing is trusted.
    assert!(rig.open_as(false).await.is_ok());

    // A parent Vibe trusts covers the project.
    write(&[parent], &[]);
    let why = failure(rig.open_as(false).await.err().expect("refused"));
    assert!(why.contains("botd does not trust this project"), "{why}");
    assert!(why.contains(parent.to_str().unwrap()), "{why}");
    assert!(why.contains("trusted_folders.toml"), "{why}");
    // botd trusts it too: nothing to say.
    assert!(rig.open_as(true).await.is_ok());

    // A closer decision of Vibe's own wins, as in Vibe.
    write(&[parent], &[&project]);
    assert!(rig.open_as(false).await.is_ok());
    write(&[&project], &[parent]);
    assert!(rig.open_as(false).await.is_err());

    // A store Vibe cannot read decides nothing.
    std::fs::write(&store, "trusted = 3").unwrap();
    assert!(rig.open_as(false).await.is_ok());
}

/// The next turn may start as soon as the engine sees a turn end. Its mark
/// must survive the end of the one before, or an interrupt of it is lost.
#[tokio::test]
async fn an_interrupt_of_the_turn_that_follows_one_still_cancels() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\n{END_TURN}expect session/prompt\n",
        init(LOAD),
        vibe_session("sess-1", "ask"),
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig.open().await;
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "one")).await.unwrap();
    until(&mut events, turn_ended).await;

    let mut second = turn(ASK, "two");
    second.turn = TurnId::from_u128(2);
    runtime.start_turn(second).await.unwrap();
    let interrupted = runtime
        .interrupt(THREAD, TurnId::from_u128(2), Duration::from_millis(700))
        .await;
    // The agent never answers the second prompt, so the wait times out; the
    // cancel is what must have been sent.
    assert_eq!(interrupted, Err(HarnessError::InterruptTimeout));
    assert!(
        rig.received()
            .iter()
            .any(|m| m["method"] == "session/cancel")
    );
    runtime.close().await;
}

/// The server waits for discovery before it opens its socket, so a silent
/// agent must not hold it for long.
#[tokio::test]
async fn a_silent_agent_holds_the_driver_for_ten_seconds_at_most() {
    let silent = "expect initialize\n".to_owned();
    let started = std::time::Instant::now();
    let rig = RigSpec::vibe(vec![silent]).build().await;
    assert!(started.elapsed() < Duration::from_secs(13));
    assert!(rig.driver.capabilities().permission_modes.is_empty());
}

#[tokio::test]
async fn botds_tool_endpoint_reaches_the_agent_as_an_mcp_server() {
    let endpoint = ToolEndpoint {
        url: "http://127.0.0.1:4100/mcp".to_owned(),
        token: "tok-secret".to_owned(),
    };
    let http = r#"{"loadSession":true,"mcpCapabilities":{"http":true}}"#;
    let session = format!(
        "{}expect session/new\nreply {}\n",
        init(http),
        vibe_session("sess-1", "ask")
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open_with(false, Some(endpoint.clone())).await.unwrap();
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    let opened = rig
        .received()
        .into_iter()
        .rfind(|m| m["method"] == "session/new")
        .unwrap();
    assert_eq!(
        opened["params"]["mcpServers"],
        json!([{
            "type": "http",
            "name": "botd",
            "url": "http://127.0.0.1:4100/mcp",
            "headers": [{"name": "Authorization", "value": "Bearer tok-secret"}],
        }])
    );
    assert!(rig.env_of(1).values().all(|v| !v.contains("tok-secret")));
    runtime.close().await;

    // An agent that cannot reach an HTTP MCP server gets no thread, rather
    // than a thread that silently lacks botd's tools.
    let session = init(LOAD);
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session { runtime, .. } = rig.open_with(false, Some(endpoint)).await.unwrap();
    let refused = runtime.ensure_thread(ensure(ASK, None)).await.unwrap_err();
    assert!(refused.to_string().contains("HTTP MCP"), "{refused}");
}

fn botd_skill() -> Skill {
    Skill {
        name: "botd".to_owned(),
        description: "What botd is.".to_owned(),
        body: "You run under botd.\n".to_owned(),
    }
}

#[tokio::test]
async fn a_new_session_gets_the_skills_in_its_first_prompt_only() {
    let session = format!(
        "{}expect session/new\nreply {}\nexpect session/prompt\n{}expect session/prompt\n{}",
        init(LOAD),
        vibe_session("sess-1", "ask"),
        END_TURN,
        END_TURN,
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig
        .open_skilled(false, None, vec![botd_skill()])
        .await
        .unwrap();
    runtime.ensure_thread(ensure(ASK, None)).await.unwrap();
    runtime.start_turn(turn(ASK, "first")).await.unwrap();
    until(&mut events, turn_ended).await;
    let second = TurnInput {
        turn: TurnId::from_u128(2),
        ..turn(ASK, "second")
    };
    runtime.start_turn(second).await.unwrap();
    until(&mut events, turn_ended).await;

    let prompts: Vec<Value> = rig
        .received()
        .into_iter()
        .filter(|m| m["method"] == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2);
    let first = &prompts[0]["params"]["prompt"];
    assert_eq!(
        first[0]["text"],
        "<skill name=\"botd\">\nYou run under botd.\n</skill>"
    );
    assert_eq!(first[1]["text"], "first");
    assert_eq!(prompts[1]["params"]["prompt"][0]["text"], "second");
    runtime.close().await;
}

#[tokio::test]
async fn a_resumed_session_is_not_given_the_skills_again() {
    let session = format!(
        "{}expect session/load\nreply {{\"modes\":{{\"currentModeId\":\"ask\",\"availableModes\":[{{\"id\":\"ask\",\"name\":\"Ask\"}}]}}}}\nexpect session/prompt\n{}",
        init(LOAD),
        END_TURN
    );
    let rig = RigSpec::vibe(vec![discovery(&vibe_session("s", "ask")), session])
        .build()
        .await;
    let Session {
        runtime,
        mut events,
    } = rig
        .open_skilled(false, None, vec![botd_skill()])
        .await
        .unwrap();
    runtime
        .ensure_thread(ensure(ASK, Some("sess-old")))
        .await
        .unwrap();
    runtime.start_turn(turn(ASK, "again")).await.unwrap();
    until(&mut events, turn_ended).await;
    let prompt = rig
        .received()
        .into_iter()
        .find(|m| m["method"] == "session/prompt")
        .unwrap();
    assert_eq!(prompt["params"]["prompt"].as_array().unwrap().len(), 1);
    assert_eq!(prompt["params"]["prompt"][0]["text"], "again");
    runtime.close().await;
}
