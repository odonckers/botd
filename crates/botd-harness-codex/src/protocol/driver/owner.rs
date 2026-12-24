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

// A read-only sandbox alone does not stop configured MCP processes.
const DISABLED: &[&str] = &[
    "shell_tool",
    "view_image",
    "goals",
    "image_generation",
    "multi_agent",
    "multi_agent_v2",
    "unified_exec",
    "apps",
    "plugins",
    "hooks",
    "computer_use",
    "skill_mcp_dependency_install",
    "remote_plugin",
    "code_mode",
    "code_mode_host",
    "external_agent_memory_import",
];

#[cfg(any(test, feature = "owner-check", feature = "local-codex"))]
pub(super) fn arguments() -> Vec<std::ffi::OsString> {
    let mut args = vec!["app-server".into()];
    for flag in DISABLED {
        args.extend(["--disable".into(), (*flag).into()]);
    }
    for setting in [
        r#"model_provider="openai""#,
        r#"web_search="disabled""#,
        "analytics.enabled=false",
        "mcp_servers={}",
    ] {
        args.extend(["-c".into(), setting.into()]);
    }
    args
}

// An empty table override can merge with existing entries. Refuse the
// effective configuration before it can launch a server. Never forward
// arbitrary diagnostics, setting values or server names.
pub(super) fn settings(config: &serde_json::Value) -> Result<()> {
    use botd_harness::HarnessError;
    let empty = |name: &str| {
        config[name]
            .as_object()
            .is_some_and(serde_json::Map::is_empty)
    };
    if !empty("mcp_servers")
        || !empty("model_providers")
        || config["model_provider"] != "openai"
        || !config["openai_base_url"].is_null()
        || !config["notify"].is_null()
        || config["web_search"] != "disabled"
        || config["analytics"]["enabled"] != false
        || DISABLED.iter().any(|k| config["features"][*k] != false)
    {
        return Err(HarnessError::Failed(
            "Codex settings are incompatible with a restricted session".into(),
        ));
    }
    Ok(())
}

#[test]
fn effective_settings_fail_closed_without_echoing_private_values() {
    use serde_json::json;
    let mut config = json!({
        "mcp_servers": {}, "model_providers": {}, "model_provider":"openai",
        "web_search":"disabled", "analytics":{"enabled":false},"features":{}
    });
    for key in DISABLED {
        config["features"][*key] = json!(false);
    }
    assert!(settings(&config).is_ok());
    for (pointer, value) in [
        ("/mcp_servers", json!({"private": {"command": "private"}})),
        ("/mcp_servers", json!(null)),
        ("/model_providers", json!({"private":{}})),
        ("/model_provider", json!("private")),
        ("/openai_base_url", json!("private")),
        ("/notify", json!(["private"])),
        ("/web_search", json!("live")),
        ("/analytics/enabled", json!(true)),
    ] {
        let mut different = config.clone();
        if let Some(field) = different.pointer_mut(pointer) {
            *field = value;
        } else {
            different[&pointer[1..]] = value;
        }
        assert!(
            !settings(&different)
                .unwrap_err()
                .to_string()
                .contains("private")
        );
    }
    for key in DISABLED {
        let mut different = config.clone();
        different["features"][*key] = json!(true);
        assert!(settings(&different).is_err());
        different["features"].as_object_mut().unwrap().remove(*key);
        assert!(settings(&different).is_err());
    }
}
