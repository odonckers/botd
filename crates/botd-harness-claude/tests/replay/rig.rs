//! The rig the replay tests share: a stand-in CLI behind a wrapper, in a
//! temporary folder with its own ledger.

use super::*;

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

pub struct Rig {
    pub dir: TempDir,
    pub ledger: Arc<ProcessLedger>,
    pub driver: Arc<dyn HarnessDriver>,
}

impl Rig {
    pub fn new(script: &str) -> Self {
        Self::with(script, &[])
    }

    pub fn with(script: &str, extra: &[(&str, &str)]) -> Self {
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
        let driver = botd_harness_claude::driver(
            ProfileId("claude".to_owned()),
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

    pub async fn open(&self) -> Session {
        self.open_with(Vec::new()).await
    }

    pub async fn open_with(&self, skills: Vec<botd_harness::Skill>) -> Session {
        self.driver
            .open_session(OpenSession {
                cwd: self.dir.path().to_owned(),
                thread: THREAD,
                trusted: false,
                tools: None,
                skills,
            })
            .await
            .expect("opens")
    }

    pub fn args(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("args"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// What the stand-in read on stdin, one JSON value per line.
    pub fn received(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("received.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|_| Value::String(l.to_owned())))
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

pub fn ensure(resume: Option<&str>) -> EnsureThread {
    EnsureThread {
        thread: THREAD,
        model: model("sonnet"),
        permission_mode: PermissionMode::ApprovalRequired,
        tools: botd_harness::domain::Tools::all(),
        resume: resume.map(|r| NativeThreadRef(r.to_owned())),
    }
}

pub fn turn(text: &str) -> TurnInput {
    nth_turn(1, text)
}

pub fn nth_turn(n: u128, text: &str) -> TurnInput {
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
pub async fn until(
    events: &mut mpsc::Receiver<HarnessEvent>,
    done: impl Fn(&HarnessEvent) -> bool,
) -> Vec<HarnessEvent> {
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

pub fn ended(event: &HarnessEvent) -> bool {
    matches!(event, HarnessEvent::TurnEnded { .. })
}

pub fn ended_turn(n: u128) -> impl Fn(&HarnessEvent) -> bool {
    move |e| matches!(e, HarnessEvent::TurnEnded { turn, .. } if *turn == TurnId::from_u128(n))
}

/// The assistant text items of the events.
pub fn replies(events: &[HarnessEvent]) -> Vec<(TurnId, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            HarnessEvent::Item {
                turn,
                content: HarnessContent::AssistantMessage { text },
                ..
            } => Some((*turn, text.clone())),
            _ => None,
        })
        .collect()
}

/// Runs turn 1, then turn 2, and returns every event of both.
pub async fn two_turns(session: &mut Session, second: &str) -> Vec<HarnessEvent> {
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
pub fn answers(rig: &Rig) -> Vec<Value> {
    rig.received()
        .into_iter()
        .filter(|v| v["type"] == "control_response")
        .map(|v| v["response"].clone())
        .collect()
}

/// Closes the session and checks the channel ended and no process is left.
pub async fn close(rig: &Rig, mut session: Session) {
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
