//! Run explicitly from a signed-in owner's terminal. Never print raw CLI frames.
use super::*;
use botd_harness::{ProcessLedger, ServerInstanceId};
use std::path::PathBuf;

const ANSWER: &str = "BOTD_SMOKE_OK";

// Check the actual reply before sending even the fixed prompt. Decode the original
// bytes so a duplicate field cannot hide a different model or a persistent thread.
fn owner_thread(raw: &str, cwd: &str, model: &str) -> Result<()> {
    #[derive(serde::Deserialize)]
    struct Reply {
        result: Settings,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Settings {
        model: String,
        model_provider: String,
        cwd: String,
        thread: Native,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Native {
        model_provider: String,
        cwd: String,
        ephemeral: bool,
    }
    let reply: Reply = serde_json::from_str(raw).map_err(|_| invalid())?;
    let r = reply.result;
    if r.model != model
        || r.model_provider != "openai"
        || r.thread.model_provider != "openai"
        || !r.thread.ephemeral
        || r.cwd != cwd
        || r.thread.cwd != cwd
    {
        return Err(invalid());
    }
    Ok(())
}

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
            _ => return Err(invalid()),
        }
        Ok(false)
    }
}

async fn exercise(profile: &mut Profile) -> Result<()> {
    let mut params = profile.settings(true);
    // Keep the vendor instructions. The offline dynamic tool fixture replaces them.
    params["selectedCapabilityRoots"] = json!([]);
    params["modelProvider"] = json!("openai");
    let model = identity(&params["model"])?;
    let request_id = profile.id + 1;
    let raw = profile
        .exchange(json!({"id":request_id,"method":"thread/start","params":params}))
        .await?;
    owner_thread(&raw, profile.restriction.home(), model)?;
    let native = profile.bind_started(THREAD, request_id, &raw)?;
    eprintln!("Codex opened a temporary read-only thread");
    profile
        .start(
            &native,
            TURN,
            "Reply with the exact text BOTD_SMOKE_OK and nothing else. Do not invoke tools.",
        )
        .await?;
    if !matches!(
        profile.next().await?,
        HarnessEvent::TurnStarted {
            thread: THREAD,
            turn: TURN
        }
    ) {
        return Err(invalid());
    }
    let mut proof = Proof::default();
    while !proof.observe(profile.next().await?)? {}
    Ok(())
}

#[test]
fn reject_unexpected_profile_or_persistent_threads() {
    let reply = json!({"result":{"model":"chosen","modelProvider":"openai","cwd":"/tmp/lab",
      "thread":{"modelProvider":"openai","cwd":"/tmp/lab","ephemeral":true}}});
    let check = |value: &Value| owner_thread(&value.to_string(), "/tmp/lab", "chosen");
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
    assert!(owner_thread(&duplicate, "/tmp/lab", "chosen").is_err());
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

#[tokio::test]
#[ignore = "requires BOTD_LIVE_CODEX pointing to a signed-in Codex 0.179.0 and sends one fixed prompt"]
async fn signed_in_owner_streams_an_ephemeral_turn() {
    let program =
        PathBuf::from(std::env::var_os("BOTD_LIVE_CODEX").expect("explicit CLI path required"));
    assert!(program.is_absolute());
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let codex_home =
        std::env::var_os("CODEX_HOME").map_or_else(|| home.join(".codex"), PathBuf::from);
    assert!(home.is_absolute() && codex_home.is_absolute());
    let dir = tempfile::tempdir().unwrap();
    let ledger = ProcessLedger::open(dir.path(), ServerInstanceId::random()).unwrap();
    let restriction = Restricted::owner(
        ledger.clone(),
        program,
        dir.path().canonicalize().unwrap(),
        home,
        codex_home,
    );
    let mut profile = Profile::connect(Arc::new(restriction), AccountMode::Owner)
        .await
        .expect("signed-in ChatGPT account required");
    eprintln!("Codex reported a ChatGPT login, checking inference");
    let result = timeout(Duration::from_secs(90), exercise(&mut profile)).await;
    profile.retire().await;
    assert_eq!(ledger.entries().unwrap().len(), 0);
    result
        .expect("live Codex deadline")
        .expect("live Codex turn failed");
}
