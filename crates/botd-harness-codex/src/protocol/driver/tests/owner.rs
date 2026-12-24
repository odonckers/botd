//! Run explicitly from a signed-in owner's terminal. Never print raw CLI frames.
use super::*;
use botd_harness::{ProcessLedger, ServerInstanceId};
use std::path::PathBuf;

const ANSWER: &str = "BOTD_SMOKE_OK";

async fn exercise(profile: &mut Profile) -> Result<()> {
    let mut params = profile.settings(true);
    // Keep the vendor instructions. The offline dynamic tool fixture replaces them.
    params["selectedCapabilityRoots"] = json!([]);
    let native = profile.bind_new(THREAD, params).await?;
    eprintln!("Codex opened a temporary read-only thread");
    profile
        .start(
            &native,
            TURN,
            "Reply with the exact text BOTD_SMOKE_OK and nothing else. Do not invoke tools.",
        )
        .await?;
    let mut streamed = false;
    let mut answered = false;
    loop {
        match profile.next().await? {
            HarnessEvent::TurnStarted {
                thread: THREAD,
                turn: TURN,
                ..
            } => {}
            HarnessEvent::Delta(Delta {
                thread: THREAD,
                turn: TURN,
                ..
            }) => streamed = true,
            HarnessEvent::Item {
                thread: THREAD,
                turn: TURN,
                content: HarnessContent::AssistantMessage { text },
                ..
            } if text.trim() == ANSWER => answered = true,
            HarnessEvent::TurnEnded {
                thread: THREAD,
                turn: TURN,
                outcome: TurnOutcome::Completed,
                ..
            } if streamed && answered => return Ok(()),
            HarnessEvent::TurnEnded { .. } => {
                return Err(HarnessError::Failed(
                    "Codex did not complete a verified streamed reply".into(),
                ));
            }
            _ => return Err(invalid()),
        }
    }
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
        dir.path().to_owned(),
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
