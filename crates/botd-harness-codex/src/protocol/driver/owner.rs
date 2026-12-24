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
