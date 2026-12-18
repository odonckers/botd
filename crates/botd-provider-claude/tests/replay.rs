//! The adapter driving a stand-in `claude` that replays a script of
//! recorded stream-json lines, as a real child process in the ledger.
//!
//! The stand-in is this test binary: [`standin`] plays the script named in
//! its environment when a wrapper script starts it in place of `claude`.
//! The wrapper records the arguments the adapter passed and answers
//! `--version` and `auth status` itself.
//!
//! [`the_real_cli_reports_it_is_signed_out`] runs the real CLI when
//! `BOTD_REAL_CLAUDE` names it, with an empty home, so it has no credential.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use botd_provider::domain::{
    ModelId, ModelSelection, NativeThreadRef, PermissionMode, ProviderContent, ProviderInstanceId,
    RequestAnswer, RequestDetails, ThreadId, TurnId, TurnOutcome, UserMessage,
};
use botd_provider::{
    EnsureThread, Environment, OpenSession, Probe, ProcessLedger, ProviderDriver, ProviderError,
    ProviderEvent, ServerInstanceId, Session, ThreadDisposition, TurnInput,
};
use serde_json::Value;
use tempfile::TempDir;
use tokio::sync::mpsc;

const SCRIPT_ENV: &str = "BOTD_STANDIN_SCRIPT";
const LOG_ENV: &str = "BOTD_STANDIN_LOG";
const WAIT: Duration = Duration::from_secs(20);

const WRAPPER: &str = r#"#!/bin/sh
case "$1" in
  --version) printf '%s (Claude Code)\n' "$BOTD_STANDIN_VERSION"; exit 0 ;;
  auth) printf '{"loggedIn":%s,"authMethod":"claude.ai"}\n' "$BOTD_STANDIN_LOGGED_IN"; exit 0 ;;
esac
printf '%s\n' "$@" > "$BOTD_STANDIN_ARGS"
exec "$BOTD_STANDIN_EXE" --exact standin --nocapture --test-threads=1
"#;

/// The stand-in's entry. A no-op in an ordinary test run.
#[test]
fn standin() {
    if let Ok(script) = std::env::var(SCRIPT_ENV) {
        play(&script);
    }
}

/// Plays `script`, then waits for the end of stdin, as the CLI does.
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
    for leaked in [
        "CLAUDECODE",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_PROJECTS_SESSION",
    ] {
        if std::env::var_os(leaked).is_some() {
            log(&format!("leaked {leaked}"));
        }
    }
    let mut stdin = std::io::stdin().lock().lines();
    let mut stdout = std::io::stdout().lock();
    // libtest has printed `test standin ... ` with no newline: end it, so
    // the first line the adapter reads is the script's.
    writeln!(stdout).expect("stdout writes");
    let (mut req, mut uuid) = (String::new(), String::new());
    for step in std::fs::read_to_string(script).expect("script").lines() {
        let (op, arg) = step.split_once(' ').unwrap_or((step, ""));
        match op {
            "" | "#" => {}
            "expect" => {
                let line = stdin.next().expect("a line").expect("stdin reads");
                log(&line);
                let value: Value = serde_json::from_str(&line).expect("json");
                let kind = match value["type"].as_str() {
                    Some("control_request") => value["request"]["subtype"].as_str(),
                    Some("control_response") => Some("response"),
                    other => other,
                };
                if kind != Some(arg) {
                    eprintln!("stand-in expected {arg}, got {line}");
                    std::process::exit(3);
                }
                if let Some(id) = value["request_id"].as_str() {
                    id.clone_into(&mut req);
                }
                if let Some(id) = value["uuid"].as_str() {
                    id.clone_into(&mut uuid);
                }
            }
            "emit" => {
                let line = arg.replace("$REQ", &req).replace("$UUID", &uuid);
                writeln!(stdout, "{line}").expect("stdout writes");
                stdout.flush().expect("stdout flushes");
            }
            "stderr" => eprintln!("{arg}"),
            "exit" => std::process::exit(arg.parse().expect("a code")),
            other => panic!("unknown step {other}"),
        }
    }
    for line in stdin.map_while(Result::ok) {
        log(&line);
    }
    std::process::exit(0);
}

/// One test's stand-in: its folder, ledger and driver.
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
    ledger: Arc<ProcessLedger>,
    driver: Arc<dyn ProviderDriver>,
}

impl Rig {
    fn new(script: &str) -> Self {
        Self::with(script, &[])
    }

    fn with(script: &str, extra: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("claude");
        write_program(&wrapper, WRAPPER);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(script);
        let exe = std::env::current_exe().unwrap();
        let path = |name: &str| dir.path().join(name).into_os_string();
        let mut env: Vec<(OsString, OsString)> = vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            (SCRIPT_ENV.into(), fixture.into_os_string()),
            (LOG_ENV.into(), path("received.jsonl")),
            ("BOTD_STANDIN_ARGS".into(), path("args")),
            ("BOTD_STANDIN_EXE".into(), exe.into_os_string()),
            ("BOTD_STANDIN_VERSION".into(), "2.1.348".into()),
            ("BOTD_STANDIN_LOGGED_IN".into(), "true".into()),
            // What a parent Claude Code session exports.
            ("CLAUDECODE".into(), "1".into()),
            ("CLAUDE_CODE_SESSION_ID".into(), "parent".into()),
            ("CLAUDE_CODE_PROJECTS_SESSION".into(), "1".into()),
        ];
        for (name, value) in extra {
            env.retain(|(n, _)| n != name);
            env.push(((*name).into(), (*value).into()));
        }
        let ledger = ProcessLedger::open(&dir.path().join("ledger"), ServerInstanceId::random())
            .expect("ledger");
        let driver = botd_provider_claude::driver(
            ProviderInstanceId("claude".to_owned()),
            wrapper,
            &Environment {
                inherited: env,
                configured: Vec::new(),
            },
            Arc::clone(&ledger),
        );
        Self {
            dir,
            ledger,
            driver,
        }
    }

    async fn open(&self) -> Session {
        self.driver
            .open_session(OpenSession {
                cwd: self.dir.path().to_owned(),
                thread: THREAD,
                trusted: false,
                tools: None,
            })
            .await
            .expect("opens")
    }

    fn args(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("args"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// What the stand-in read on stdin, one JSON value per line.
    fn received(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("received.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|_| Value::String(l.to_owned())))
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

fn ensure(resume: Option<&str>) -> EnsureThread {
    EnsureThread {
        thread: THREAD,
        model: model("sonnet"),
        permission_mode: PermissionMode::ApprovalRequired,
        tools: botd_provider::domain::Tools::all(),
        resume: resume.map(|r| NativeThreadRef(r.to_owned())),
    }
}

fn turn(text: &str) -> TurnInput {
    nth_turn(1, text)
}

fn nth_turn(n: u128, text: &str) -> TurnInput {
    TurnInput {
        thread: THREAD,
        turn: TurnId::from_u128(n),
        message: UserMessage {
            text: text.to_owned(),
            attachments: vec![],
        },
        model: model("sonnet"),
        permission_mode: PermissionMode::ApprovalRequired,
    }
}

/// Takes events until one matches, and returns all of them.
async fn until(
    events: &mut mpsc::Receiver<ProviderEvent>,
    done: impl Fn(&ProviderEvent) -> bool,
) -> Vec<ProviderEvent> {
    let mut seen = Vec::new();
    tokio::time::timeout(WAIT, async {
        while let Some(event) = events.recv().await {
            let last = done(&event);
            seen.push(event);
            if last {
                return;
            }
        }
        panic!("the channel ended first: {seen:?}");
    })
    .await
    .unwrap_or_else(|_| panic!("timed out"));
    seen
}

fn ended(event: &ProviderEvent) -> bool {
    matches!(event, ProviderEvent::TurnEnded { .. })
}

fn ended_turn(n: u128) -> impl Fn(&ProviderEvent) -> bool {
    move |e| matches!(e, ProviderEvent::TurnEnded { turn, .. } if *turn == TurnId::from_u128(n))
}

/// The assistant text items of the events.
fn replies(events: &[ProviderEvent]) -> Vec<(TurnId, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            ProviderEvent::Item {
                turn,
                content: ProviderContent::AssistantMessage { text },
                ..
            } => Some((*turn, text.clone())),
            _ => None,
        })
        .collect()
}

/// Runs turn 1, then turn 2, and returns every event of both.
async fn two_turns(session: &mut Session, second: &str) -> Vec<ProviderEvent> {
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session
        .runtime
        .start_turn(nth_turn(1, "first"))
        .await
        .unwrap();
    let mut events = until(&mut session.events, ended_turn(1)).await;
    session
        .runtime
        .start_turn(nth_turn(2, second))
        .await
        .unwrap();
    events.extend(until(&mut session.events, ended_turn(2)).await);
    events
}

/// The answers botd sent to the CLI's control requests.
fn answers(rig: &Rig) -> Vec<Value> {
    rig.received()
        .into_iter()
        .filter(|v| v["type"] == "control_response")
        .map(|v| v["response"].clone())
        .collect()
}

/// Closes the session and checks the channel ended and no process is left.
async fn close(rig: &Rig, mut session: Session) {
    tokio::time::timeout(WAIT, session.runtime.close())
        .await
        .expect("close returns");
    tokio::time::timeout(WAIT, async {
        while session.events.recv().await.is_some() {}
    })
    .await
    .expect("the channel ends");
    assert_eq!(rig.ledger.entries().unwrap(), vec![], "a process was left");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_runs_through_a_real_process_and_the_child_gets_no_parent_session() {
    let rig = Rig::new("turn.script");
    let mut session = rig.open().await;
    let native = session.runtime.ensure_thread(ensure(None)).await.unwrap();
    assert!(uuid::Uuid::parse_str(&native.0).is_ok(), "{native:?}");
    // Asked again for the same thread, the session hosts it already.
    assert_eq!(
        session.runtime.ensure_thread(ensure(None)).await.unwrap(),
        native
    );
    let args = rig.args();
    for flag in [
        "-p",
        "--input-format",
        "--output-format",
        "--verbose",
        "--include-partial-messages",
    ] {
        assert!(args.iter().any(|a| a == flag), "{flag} in {args:?}");
    }
    let after = |flag: &str| args.iter().skip_while(|a| *a != flag).nth(1).cloned();
    assert_eq!(after("--permission-prompt-tool").as_deref(), Some("stdio"));
    assert_eq!(after("--permission-mode").as_deref(), Some("default"));
    assert_eq!(after("--model").as_deref(), Some("sonnet"));
    assert_eq!(after("--session-id"), Some(native.0.clone()));
    // The rig's project is not trusted: the CLI loads only user settings.
    assert_eq!(after("--setting-sources").as_deref(), Some("user"));
    // The CLI starts no model turns of its own: no background tasks, no
    // tools that wake it later.
    assert!(
        after("--settings")
            .is_some_and(|s| s.contains(r#""CLAUDE_CODE_DISABLE_BACKGROUND_TASKS":"1""#)),
        "{args:?}"
    );
    let disallowed = after("--disallowedTools").unwrap_or_default();
    for tool in ["Monitor", "ScheduleWakeup", "CronCreate", "Workflow"] {
        assert!(
            disallowed.split(',').any(|t| t == tool),
            "{tool} in {disallowed}"
        );
    }
    // Full access can be switched on later wherever the CLI allows it.
    assert_eq!(
        args.iter()
            .any(|a| a == "--allow-dangerously-skip-permissions"),
        !rustix::process::geteuid().is_root()
    );

    session
        .runtime
        .start_turn(turn("fix the test"))
        .await
        .unwrap();
    let events = until(&mut session.events, ended).await;
    assert!(events.contains(&ProviderEvent::TurnStarted {
        thread: THREAD,
        turn: TURN
    }));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ProviderEvent::Item { .. }))
            .count(),
        6
    );
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnEnded {
            outcome: TurnOutcome::Completed,
            disposition: ThreadDisposition::Reusable,
            ..
        })
    ));
    let received = rig.received();
    let message = received
        .iter()
        .find(|v| v["type"] == "user")
        .expect("the message");
    assert_eq!(message["message"]["content"][0]["text"], "fix the test");
    assert_eq!(message["uuid"], TURN.as_uuid().to_string());
    assert!(
        !received
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.starts_with("leaked"))),
        "{received:?}"
    );
    close(&rig, session).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_approval_goes_back_to_the_cli_with_its_own_answer() {
    let rig = Rig::new("approval.script");
    let mut session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session.runtime.start_turn(turn("clean up")).await.unwrap();
    let events = until(&mut session.events, |e| {
        matches!(e, ProviderEvent::RequestOpened { .. })
    })
    .await;
    let Some(ProviderEvent::RequestOpened { request, .. }) = events.last() else {
        unreachable!()
    };
    session
        .runtime
        .answer(
            THREAD,
            *request,
            RequestAnswer::Choose {
                option: "allow".to_owned(),
            },
        )
        .await
        .unwrap();
    let events = until(&mut session.events, ended).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProviderEvent::RequestWithdrawn { .. }))
    );
    let answer = rig
        .received()
        .into_iter()
        .find(|v| v["type"] == "control_response")
        .expect("the answer");
    assert_eq!(answer["response"]["request_id"], "perm-7");
    assert_eq!(answer["response"]["response"]["behavior"], "allow");
    assert_eq!(
        answer["response"]["response"]["updatedInput"]["command"],
        "rm -rf target"
    );
    assert_eq!(answer["response"]["response"]["toolUseID"], "toolu_01Rm");
    close(&rig, session).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_interrupt_is_sent_as_a_control_request_and_ends_the_turn_interrupted() {
    let rig = Rig::new("interrupt.script");
    let mut session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session.runtime.start_turn(turn("wait")).await.unwrap();
    until(&mut session.events, |e| {
        matches!(e, ProviderEvent::Item { .. })
    })
    .await;
    session.runtime.interrupt(THREAD, TURN, WAIT).await.unwrap();
    let events = until(&mut session.events, ended).await;
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnEnded {
            outcome: TurnOutcome::Interrupted,
            disposition: ThreadDisposition::Reusable,
            ..
        })
    ));
    close(&rig, session).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cli_that_dies_mid_turn_fails_the_turn_with_its_stderr_and_ends_the_stream() {
    let rig = Rig::new("crash.script");
    let mut session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session.runtime.start_turn(turn("build")).await.unwrap();
    let events = until(&mut session.events, ended).await;
    assert_eq!(
        events.last(),
        Some(&ProviderEvent::TurnEnded {
            thread: THREAD,
            turn: TURN,
            outcome: TurnOutcome::Failed {
                message: "the claude process exited: Error: the API connection was reset"
                    .to_owned()
            },
            disposition: ThreadDisposition::Broken,
            prompt_dropped: false,
        })
    );
    close(&rig, session).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_out_cli_is_refused_at_the_handshake() {
    let rig = Rig::new("signed-out-handshake.script");
    let session = rig.open().await;
    assert_eq!(
        session.runtime.ensure_thread(ensure(None)).await,
        Err(ProviderError::SignInRequired)
    );
    close(&rig, session).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resume_of_a_missing_conversation_fails_with_the_clis_reason() {
    let rig = Rig::new("resume-missing.script");
    let session = rig.open().await;
    let resume = "6f1c2d3e-0000-4000-8000-000000000001";
    let result = session.runtime.ensure_thread(ensure(Some(resume))).await;
    let Err(ProviderError::Failed(reason)) = result else {
        panic!("a failure: {result:?}");
    };
    assert!(reason.contains("No conversation found"), "{reason}");
    let args = rig.args();
    let at = args.iter().position(|a| a == "--resume").expect("--resume");
    assert_eq!(args[at + 1], resume);
    assert!(!args.iter().any(|a| a == "--session-id"));
    close(&rig, session).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unsupported_version_is_refused_at_the_handshake_and_by_the_probe() {
    let rig = Rig::with("turn.script", &[("BOTD_STANDIN_VERSION", "2.0.9")]);
    assert_eq!(
        rig.driver.probe().await,
        Probe::UnsupportedVersion {
            version: "2.0.9".to_owned()
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_probe_reports_the_version_and_sign_in_state() {
    let rig = Rig::new("turn.script");
    assert_eq!(
        rig.driver.probe().await,
        Probe::Ready {
            version: "2.1.348".to_owned()
        }
    );
    let rig = Rig::with("turn.script", &[("BOTD_STANDIN_LOGGED_IN", "false")]);
    assert_eq!(
        rig.driver.probe().await,
        Probe::SignInRequired {
            version: "2.1.348".to_owned()
        }
    );
    assert_eq!(rig.ledger.entries().unwrap(), vec![]);
    let missing = botd_provider_claude::driver(
        ProviderInstanceId("claude".to_owned()),
        PathBuf::from("/nonexistent/claude"),
        &Environment::default(),
        Arc::clone(&rig.ledger),
    );
    assert_eq!(missing.probe().await, Probe::NotInstalled);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_closed_before_its_thread_ends_its_stream() {
    let rig = Rig::new("turn.script");
    let session = rig.open().await;
    close(&rig, session).await;
}

/// The real CLI, with no credential: the probe and the handshake both say
/// so. Runs only when `BOTD_REAL_CLAUDE` names the executable.
#[tokio::test(flavor = "multi_thread")]
async fn the_real_cli_reports_it_is_signed_out() {
    let Some(program) = std::env::var_os("BOTD_REAL_CLAUDE") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let program = PathBuf::from(program);
    let bin = program.parent().unwrap().as_os_str().to_owned();
    let mut path = bin;
    path.push(":/usr/bin:/bin");
    let env: Vec<(OsString, OsString)> = vec![
        ("HOME".into(), dir.path().as_os_str().to_owned()),
        ("PATH".into(), path),
    ];
    let ledger =
        ProcessLedger::open(&dir.path().join("ledger"), ServerInstanceId::random()).unwrap();
    let driver = botd_provider_claude::driver(
        ProviderInstanceId("claude".to_owned()),
        program,
        &Environment {
            inherited: env,
            configured: Vec::new(),
        },
        Arc::clone(&ledger),
    );
    let Probe::SignInRequired { version } = driver.probe().await else {
        panic!("signed out");
    };
    println!("real claude {version}");
    let session = driver
        .open_session(OpenSession {
            cwd: dir.path().to_owned(),
            thread: THREAD,
            trusted: false,
            tools: None,
        })
        .await
        .unwrap();
    let mut request = ensure(None);
    request.model = model("default");
    assert_eq!(
        session.runtime.ensure_thread(request).await,
        Err(ProviderError::SignInRequired)
    );
    tokio::time::timeout(WAIT, session.runtime.close())
        .await
        .unwrap();
    drop(session);
    assert_eq!(ledger.entries().unwrap(), vec![]);
}

/// B1. The CLI reports a finished background task in a model turn of its
/// own while the user's second message waits. That turn is not the user's:
/// the user's turn starts after it and gets its own reply.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_the_cli_starts_itself_is_not_credited_to_the_users_next_turn() {
    let rig = Rig::new("cli-started-turn-overlaps.script");
    let mut session = rig.open().await;
    let events = two_turns(&mut session, "what is two plus two").await;
    let second = TurnId::from_u128(2);
    assert!(events.contains(&ProviderEvent::TurnStarted {
        thread: THREAD,
        turn: second
    }));
    assert_eq!(
        replies(&events),
        [
            (TURN, "background".to_owned()),
            (TURN, "TOOL DONE".to_owned()),
            (second, "hello from fake".to_owned()),
        ]
    );
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnEnded {
            outcome: TurnOutcome::Completed,
            ..
        })
    ));
    close(&rig, session).await;
}

/// B1. A turn the CLI started itself asks to run a tool while no botd turn
/// is open. Nobody is asked, the CLI is told no, and the next turn runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_a_turn_the_cli_started_asks_for_while_idle_is_refused() {
    let rig = Rig::new("cli-started-turn-asks-while-idle.script");
    let mut session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session
        .runtime
        .start_turn(nth_turn(1, "first"))
        .await
        .unwrap();
    let mut events = until(&mut session.events, ended_turn(1)).await;
    // The CLI's own turn runs while botd is idle, as it did when recorded.
    tokio::time::timeout(WAIT, async {
        while answers(&rig).is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the ask is answered");
    session
        .runtime
        .start_turn(nth_turn(2, "hello again"))
        .await
        .unwrap();
    events.extend(until(&mut session.events, ended_turn(2)).await);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, ProviderEvent::RequestOpened { .. })),
        "{events:?}"
    );
    let [answer] = answers(&rig).try_into().expect("one answer");
    assert_eq!(answer["request_id"], "1c7b56a0-07ba-4bfe-9bba-dcb3c995eac8");
    assert_eq!(answer["subtype"], "success");
    assert_eq!(answer["response"]["behavior"], "deny");
    assert_eq!(
        replies(&events).last(),
        Some(&(TurnId::from_u128(2), "hello from fake".to_owned()))
    );
    close(&rig, session).await;
}

/// B1. The same ask while the user's message is queued is not the user's
/// either. The message then joins the CLI's turn part way through, and its
/// turn ends at the result that names it, which comes after its end.
#[tokio::test(flavor = "multi_thread")]
async fn a_tool_a_turn_the_cli_started_asks_for_while_a_message_waits_is_refused() {
    let rig = Rig::new("cli-started-turn-asks-while-message-queued.script");
    let mut session = rig.open().await;
    let events = two_turns(&mut session, "what is two plus two").await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, ProviderEvent::RequestOpened { .. })),
        "{events:?}"
    );
    let [answer] = answers(&rig).try_into().expect("one answer");
    assert_eq!(answer["response"]["behavior"], "deny");
    let second = TurnId::from_u128(2);
    assert_eq!(
        replies(&events)
            .into_iter()
            .filter(|(t, _)| *t == second)
            .collect::<Vec<_>>(),
        [(second, "TOOL DONE".to_owned())]
    );
    assert!(matches!(
        events.last(),
        Some(ProviderEvent::TurnEnded {
            outcome: TurnOutcome::Completed,
            ..
        })
    ));
    close(&rig, session).await;
}

/// S2. A message the CLI would run as its own slash command is refused
/// before it is sent. When the CLI resets its conversation anyway, the next
/// `ensure_thread` names the new one, which the engine records.
#[tokio::test(flavor = "multi_thread")]
async fn a_slash_command_is_refused_and_a_reset_conversation_is_rebound() {
    let rig = Rig::new("clear.script");
    let mut session = rig.open().await;
    let native = session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session
        .runtime
        .start_turn(nth_turn(1, "before the clear"))
        .await
        .unwrap();
    until(&mut session.events, ended_turn(1)).await;
    for command in ["/clear", "/reset", "/compact keep the plan", "/model opus"] {
        let refused = session.runtime.start_turn(nth_turn(2, command)).await;
        assert!(
            matches!(&refused, Err(ProviderError::Failed(m)) if m.contains("slash command")),
            "{command}: {refused:?}"
        );
    }
    assert_eq!(
        rig.received()
            .iter()
            .filter(|v| v["type"] == "user")
            .count(),
        1
    );
    // The stand-in answers this one with the CLI's own /clear lines.
    session
        .runtime
        .start_turn(nth_turn(2, "start over"))
        .await
        .unwrap();
    until(&mut session.events, ended_turn(2)).await;
    let rebound = session.runtime.ensure_thread(ensure(None)).await.unwrap();
    assert_ne!(rebound, native);
    assert_eq!(rebound.0, "cdacbb95-325e-4a10-96e4-524e5bbf61f9");
    session
        .runtime
        .start_turn(nth_turn(3, "after the clear"))
        .await
        .unwrap();
    until(&mut session.events, ended_turn(3)).await;
    close(&rig, session).await;
}

/// S3. The CLI's permission suggestions are options of the request, and
/// the one picked goes back as `updatedPermissions`.
#[tokio::test(flavor = "multi_thread")]
async fn the_clis_permission_suggestions_are_options_and_go_back_when_picked() {
    let rig = Rig::new("permission-suggestion.script");
    let mut session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session
        .runtime
        .start_turn(nth_turn(1, "make a folder"))
        .await
        .unwrap();
    let events = until(&mut session.events, |e| {
        matches!(e, ProviderEvent::RequestOpened { .. })
    })
    .await;
    let Some(ProviderEvent::RequestOpened {
        request,
        details: RequestDetails::Approval { options, .. },
        ..
    }) = events.last()
    else {
        panic!("an approval: {events:?}");
    };
    let options: Vec<_> = options
        .iter()
        .map(|o| (o.id.as_str(), o.label.as_str()))
        .collect();
    assert_eq!(
        options,
        [
            ("allow", "Allow"),
            (
                "suggestion:0",
                "Allow, and always allow Bash(mkdir -p sub) in this project's local settings"
            ),
            (
                "suggestion:1",
                "Allow, and allow access to /tmp/wc-probe/cwd for this session"
            ),
            (
                "suggestion:2",
                "Allow, and switch to acceptEdits mode for this session"
            ),
            ("deny", "Deny"),
        ]
    );
    let choose = |option: &str| RequestAnswer::Choose {
        option: option.to_owned(),
    };
    assert!(
        session
            .runtime
            .answer(THREAD, *request, choose("suggestion:3"))
            .await
            .is_err()
    );
    session
        .runtime
        .answer(THREAD, *request, choose("suggestion:0"))
        .await
        .unwrap();
    until(&mut session.events, ended_turn(1)).await;
    session
        .runtime
        .start_turn(nth_turn(2, "again"))
        .await
        .unwrap();
    let events = until(&mut session.events, ended_turn(2)).await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, ProviderEvent::RequestOpened { .. })),
        "{events:?}"
    );
    let [answer] = answers(&rig).try_into().expect("one answer");
    assert_eq!(answer["response"]["behavior"], "allow");
    assert_eq!(
        answer["response"]["updatedPermissions"],
        serde_json::json!([{
            "type": "addRules",
            "rules": [{"toolName": "Bash", "ruleContent": "mkdir -p sub"}],
            "behavior": "allow",
            "destination": "localSettings",
        }])
    );
    close(&rig, session).await;
}

/// S3. A suggestion that switches the CLI's mode leaves the session in that
/// mode, so a next turn in another mode switches it back first.
#[tokio::test(flavor = "multi_thread")]
async fn a_picked_mode_suggestion_is_switched_back_for_a_turn_in_another_mode() {
    let rig = Rig::new("permission-suggestion-set-mode.script");
    let mut session = rig.open().await;
    session.runtime.ensure_thread(ensure(None)).await.unwrap();
    session
        .runtime
        .start_turn(nth_turn(1, "make a folder"))
        .await
        .unwrap();
    let events = until(&mut session.events, |e| {
        matches!(e, ProviderEvent::RequestOpened { .. })
    })
    .await;
    let Some(ProviderEvent::RequestOpened { request, .. }) = events.last() else {
        unreachable!()
    };
    session
        .runtime
        .answer(
            THREAD,
            *request,
            RequestAnswer::Choose {
                option: "suggestion:2".to_owned(),
            },
        )
        .await
        .unwrap();
    until(&mut session.events, ended_turn(1)).await;
    session
        .runtime
        .start_turn(nth_turn(2, "again"))
        .await
        .unwrap();
    until(&mut session.events, ended_turn(2)).await;
    let received = rig.received();
    let set = received
        .iter()
        .find(|v| v["request"]["subtype"] == "set_permission_mode")
        .expect("the mode is set back");
    assert_eq!(set["request"]["mode"], "default");
    close(&rig, session).await;
}

/// N3. The effort option is the CLI's `--effort`; any other option is
/// refused before a process starts.
#[tokio::test(flavor = "multi_thread")]
async fn effort_is_passed_as_the_clis_flag_and_other_options_are_refused() {
    let rig = Rig::new("turn.script");
    let session = rig.open().await;
    let mut request = ensure(None);
    request.model.options = BTreeMap::from([("speed".to_owned(), "fast".to_owned())]);
    let refused = session.runtime.ensure_thread(request).await;
    assert!(
        matches!(refused, Err(ProviderError::Failed(_))),
        "{refused:?}"
    );
    assert_eq!(rig.ledger.entries().unwrap(), vec![]);
    let mut request = ensure(None);
    request.model.options = BTreeMap::from([("effort".to_owned(), "high".to_owned())]);
    session.runtime.ensure_thread(request).await.unwrap();
    let args = rig.args();
    let at = args.iter().position(|a| a == "--effort").expect("--effort");
    assert_eq!(args[at + 1], "high");
    close(&rig, session).await;
}

/// N2. The CLI refuses to bypass permissions as root, so full access is not
/// declared there, and asked for anyway it fails with the reason.
#[tokio::test(flavor = "multi_thread")]
async fn full_access_is_declared_only_where_the_cli_allows_it() {
    let rig = Rig::new("turn.script");
    let root = rustix::process::geteuid().is_root();
    assert_eq!(
        rig.driver
            .capabilities()
            .permission_modes
            .contains(&PermissionMode::FullAccess),
        !root
    );
    if !root {
        return;
    }
    let session = rig.open().await;
    let mut request = ensure(None);
    request.permission_mode = PermissionMode::FullAccess;
    let refused = session.runtime.ensure_thread(request).await;
    assert!(
        matches!(&refused, Err(ProviderError::Failed(m)) if m.contains("root")),
        "{refused:?}"
    );
    assert_eq!(rig.ledger.entries().unwrap(), vec![]);
    close(&rig, session).await;
}

/// N4. A minor version past the newest one checked is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_newer_minor_version_than_the_one_checked_is_refused() {
    let rig = Rig::with("turn.script", &[("BOTD_STANDIN_VERSION", "2.2.0")]);
    assert_eq!(
        rig.driver.probe().await,
        Probe::UnsupportedVersion {
            version: "2.2.0".to_owned()
        }
    );
}
