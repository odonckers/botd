//! Confirm the signed-in App Server honored the restricted thread settings.
use super::{Result, invalid};

// Check the actual reply before sending even the fixed prompt. Decode the original
// bytes so a duplicate field cannot hide a different model or a persistent thread.
pub(super) fn check(raw: &str, cwd: &str, model: &str) -> Result<()> {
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

pub(super) const PROMPT: &str =
    "Reply with the exact text BOTD_SMOKE_OK and nothing else. Do not invoke tools.";

pub(super) fn instructions(skills: &[botd_harness::Skill]) -> Result<Option<String>> {
    match skills {
        [] => Ok(None),
        [skill]
            if skill.name == "botd"
                && !skill.body.trim().is_empty()
                && skill.body.len() <= 32 * 1024
                && !skill.body.contains('\0') =>
        {
            Ok(botd_harness::skills_text(skills))
        }
        _ => Err(botd_harness::HarnessError::Unsupported),
    }
}

/// One fixed owner check in a disposable project, for daemon integration tests.
/// No plan login is registered by the production daemon. The CLI alone handles
/// sign-in. The caller provides directory names, never credentials.
#[cfg(feature = "owner-check")]
pub fn owner_check(
    ledger: std::sync::Arc<botd_harness::ProcessLedger>,
    program: std::path::PathBuf,
    project: std::path::PathBuf,
    home: std::path::PathBuf,
    codex_home: std::path::PathBuf,
    model: super::ModelId,
) -> Result<std::sync::Arc<dyn botd_harness::HarnessDriver>> {
    use botd_harness::{HarnessError, domain::ProfileId};
    use std::sync::Arc;
    if [&program, &project, &home, &codex_home]
        .iter()
        .any(|path| !path.is_absolute())
        || project.to_str().is_none()
        || !super::known(&model.0)
    {
        return Err(HarnessError::Unsupported);
    }
    let launcher = super::Restricted::owner(ledger, program, project, home, codex_home, model);
    Ok(Arc::new(super::runtime::Driver::new(
        ProfileId("owner".into()),
        Arc::new(launcher),
    )))
}
