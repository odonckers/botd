//! Run explicitly from a signed-in owner's terminal. Never print raw CLI frames.
use super::*;
use botd_harness::{
    EnsureThread, HarnessDriver, OpenSession, ProcessLedger, ServerInstanceId, Session, TurnInput,
    domain::{
        Feature, ModelId, ModelSelection, NativeThreadRef, PermissionMode, ProfileId, Tools,
        UserMessage,
    },
};
use std::path::PathBuf;

const ANSWER: &str = "BOTD_SMOKE_OK";

#[derive(Default)]
struct Proof {
    item: Option<botd_harness::domain::ItemId>,
    streamed: String,
    answered: bool,
}

impl Proof {
    fn observe(&mut self, event: HarnessEvent) -> Result<bool> {
        match event {
            HarnessEvent::Delta(Delta {
                thread: THREAD,
                turn: TURN,
                item,
                text,
                channel: DeltaChannel::AssistantText,
            }) if !self.answered
                && self.item.is_none_or(|id| id == item)
                && text.len() <= 128 - self.streamed.len() =>
            {
                self.item = Some(item);
                self.streamed.push_str(&text);
            }
            HarnessEvent::Item {
                thread: THREAD,
                turn: TURN,
                item,
                content: HarnessContent::AssistantMessage { text },
                outcome:
                    Some(ItemOutcome {
                        status: ClosedStatus::Completed,
                        ..
                    }),
            } if !self.answered
                && self.item == Some(item)
                && self.streamed == text
                && text.trim() == ANSWER =>
            {
                self.answered = true;
            }
            HarnessEvent::TurnEnded {
                thread: THREAD,
                turn: TURN,
                outcome: TurnOutcome::Completed,
                prompt_dropped: false,
                ..
            } if self.answered => return Ok(true),
            HarnessEvent::TurnEnded {
                thread: THREAD,
                turn: TURN,
                outcome: TurnOutcome::Failed { message },
                ..
            } => return Err(HarnessError::Failed(message)),
            _ => return Err(invalid()),
        }
        Ok(false)
    }
}

fn request(cwd: PathBuf) -> OpenSession {
    OpenSession {
        thread: THREAD,
        cwd,
        trusted: false,
        tools: None,
        skills: vec![],
    }
}

fn ensure(model: &str) -> EnsureThread {
    EnsureThread {
        thread: THREAD,
        model: ModelSelection {
            model: ModelId(model.into()),
            options: std::collections::BTreeMap::new(),
        },
        permission_mode: PermissionMode::ApprovalRequired,
        tools: Tools::all(),
        resume: None,
    }
}

fn prompt(model: &str) -> TurnInput {
    TurnInput {
        thread: THREAD,
        turn: TURN,
        model: ensure(model).model,
        permission_mode: PermissionMode::ApprovalRequired,
        message: UserMessage {
            text: super::super::owner::PROMPT.into(),
            attachments: vec![],
        },
    }
}

async fn exercise(session: &mut Session, model: &str) -> Result<()> {
    session.runtime.start_turn(prompt(model)).await?;
    if !matches!(
        session.events.recv().await,
        Some(HarnessEvent::TurnStarted {
            thread: THREAD,
            turn: TURN
        })
    ) {
        return Err(invalid());
    }
    let mut proof = Proof::default();
    while let Some(event) = session.events.recv().await {
        if proof.observe(event)? {
            return Ok(());
        }
    }
    Err(HarnessError::SessionStopped)
}

async fn finish(session: Session) {
    // Even after a failed assertion or deadline the worker must be able to drain
    // the bounded event queue before acknowledging Close.
    drop(session.events);
    timeout(Duration::from_secs(20), session.runtime.close())
        .await
        .expect("driver shutdown deadline");
}

#[test]
fn reject_unexpected_profile_or_persistent_threads() {
    let reply = json!({"result":{"model":"chosen","modelProvider":"openai","cwd":"/tmp/lab",
      "thread":{"modelProvider":"openai","cwd":"/tmp/lab","ephemeral":true}}});
    let check =
        |value: &Value| super::super::owner::check(&value.to_string(), "/tmp/lab", "chosen");
    assert!(check(&reply).is_ok());
    for key in [
        "/result/model",
        "/result/modelProvider",
        "/result/cwd",
        "/result/thread/modelProvider",
        "/result/thread/cwd",
        "/result/thread/ephemeral",
    ] {
        let mut other = reply.clone();
        *other.pointer_mut(key).unwrap() = if key.ends_with("ephemeral") {
            json!(false)
        } else {
            json!("other")
        };
        assert!(check(&other).is_err());
    }
    let duplicate = reply.to_string().replace(
        r#""ephemeral":true"#,
        r#""ephemeral":false,"ephemeral":true"#,
    );
    assert!(super::super::owner::check(&duplicate, "/tmp/lab", "chosen").is_err());
}

#[test]
fn require_the_same_answer_in_the_stream_and_completed_item() {
    let delta = |part: &str| {
        HarnessEvent::Delta(Delta {
            thread: THREAD,
            turn: TURN,
            item: ids::item(THREAD, TURN, "msg"),
            channel: DeltaChannel::AssistantText,
            text: part.into(),
        })
    };
    let answer = |id: &str| HarnessEvent::Item {
        thread: THREAD,
        turn: TURN,
        item: ids::item(THREAD, TURN, id),
        content: HarnessContent::AssistantMessage {
            text: ANSWER.into(),
        },
        outcome: Some(ItemOutcome {
            status: ClosedStatus::Completed,
            result: None,
        }),
    };
    let mut proof = Proof::default();
    assert!(proof.observe(answer("msg")).is_err());
    assert!(!proof.observe(delta("BOTD_")).unwrap());
    assert!(proof.observe(answer("msg")).is_err());
    assert!(!proof.observe(delta("SMOKE_OK")).unwrap());
    assert!(proof.observe(answer("different")).is_err());
    assert!(!proof.observe(answer("msg")).unwrap());
    assert!(proof.observe(delta("suffix")).is_err());
    assert!(proof.observe(answer("msg")).is_err());
    assert!(
        proof
            .observe(HarnessEvent::TurnEnded {
                thread: THREAD,
                turn: TURN,
                outcome: TurnOutcome::Completed,
                disposition: ThreadDisposition::Reusable,
                prompt_dropped: false
            })
            .unwrap()
    );
}

mod session;

#[tokio::test]
#[ignore = "requires a signed-in Codex 0.179.0, does not start a turn"]
async fn signed_in_owner_opens_an_ephemeral_session() {
    signed_in(false).await;
}

#[tokio::test]
#[ignore = "requires BOTD_LIVE_CODEX pointing to a signed-in Codex 0.179.0 and sends one fixed prompt"]
async fn signed_in_owner_streams_an_ephemeral_turn() {
    signed_in(true).await;
}

async fn signed_in(send: bool) {
    let program =
        PathBuf::from(std::env::var_os("BOTD_LIVE_CODEX").expect("explicit CLI path required"));
    assert!(program.is_absolute());
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let codex_home =
        std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    assert!(home.is_absolute() && codex_home.is_absolute());
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let project = tempfile::tempdir().unwrap();
    let cwd = project.path().canonicalize().unwrap();
    let model = std::env::var("BOTD_LIVE_CODEX_MODEL").unwrap_or_else(|_| "gpt-5.4".into());
    let restriction = Restricted::owner(
        ledger.clone(),
        program,
        cwd.clone(),
        home,
        codex_home,
        ModelId(model.clone()),
    );
    let driver = runtime::Driver::new(ProfileId("owner".into()), Arc::new(restriction));
    let mut open = request(cwd);
    open.skills.push(botd_harness::Skill {
        name: "botd".into(),
        description: "About the session".into(),
        body: "You run as a plain session. You cannot change botd's settings.".into(),
    });
    let mut session = driver
        .open_session(open)
        .await
        .expect("signed-in ChatGPT account required");
    eprintln!("Codex reported a ChatGPT login through the session driver");
    let result = timeout(Duration::from_secs(90), async {
        session.runtime.ensure_thread(ensure(&model)).await?;
        eprintln!("Codex confirmed the temporary read-only thread and requested model");
        if send {
            exercise(&mut session, &model).await?;
        }
        Ok::<_, HarnessError>(())
    })
    .await;
    finish(session).await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
    result
        .expect("live Codex deadline")
        .expect("live Codex session failed");
}

#[cfg(feature = "local-codex")]
#[tokio::test]
#[ignore = "requires signed-in Codex 0.179.0, opens a thread without inference"]
async fn local_driver_opens_outside_the_project() {
    let program =
        PathBuf::from(std::env::var_os("BOTD_LIVE_CODEX").expect("explicit CLI path required"));
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let codex_home =
        std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let driver = super::super::local::local_driver(
        ledger.clone(),
        program,
        home,
        codex_home,
        ModelId("gpt-5.4".into()),
        super::super::local::LocalProfile::Ephemeral,
    )
    .unwrap();
    assert!(!driver.accepts_bot_sessions());
    let project = tempfile::tempdir().unwrap();
    let mut open = request(project.path().canonicalize().unwrap());
    open.trusted = true;
    let session = driver
        .open_session(open)
        .await
        .expect("local owner CLI startup failed");
    let result = session.runtime.ensure_thread(ensure("gpt-5.4")).await;
    finish(session).await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
    assert!(result.is_ok());
    assert!(project.path().read_dir().unwrap().next().is_none());
}
