//! Explicit single-owner sessions. A configured profile must not turn
//! into a shared plan login just because a TCP listener was enabled.
use super::{Config, HarnessDriver, ProcessLedger, Profile, executable, home};
use botd_client::domain::ModelId;
use std::{collections::BTreeSet, path::Path, sync::Arc};

pub(super) fn local(
    name: &str,
    profile: &Profile,
    ledger: &Arc<ProcessLedger>,
    config: &Config,
    configured: &BTreeSet<String>,
) -> Result<Arc<dyn HarnessDriver>, String> {
    use botd_harness_codex::LocalProfile;
    let mode = match name {
        "codex" => LocalProfile::Ephemeral,
        "codex-history" => LocalProfile::Retain,
        "codex-review" => LocalProfile::Review,
        "codex-create" => LocalProfile::Create,
        "codex-edit" => LocalProfile::Edit,
        "codex-check" => LocalProfile::Check,
        "codex-chat" => LocalProfile::Chat,
        "codex-task" => LocalProfile::Task,
        "codex-coordinator" => LocalProfile::Coordinator,
        "codex-worker" => LocalProfile::Worker,
        _ => {
            return Err(
                "use codex, codex-history, codex-review, codex-create, codex-edit, codex-check, codex-chat, codex-task, codex-coordinator or codex-worker for local Codex".into(),
            );
        }
    };
    if !configured.contains(name) || !config.server.listen.is_empty() {
        return Err(
            "the local Codex build requires an explicit profile and no TCP listeners".into(),
        );
    }
    let settings = &profile.settings;
    if !settings.args.is_empty()
        || !settings.inherit_env.is_empty()
        || !settings.env.is_empty()
        || !settings.env_files.is_empty()
        || settings.max_sessions.get().get() != 1
    {
        return Err(
            "local Codex requires max_sessions = 1 and no custom arguments or environment".into(),
        );
    }
    if config.threads.permission_mode != botd_config::value::PermissionMode::ApprovalRequired
        || !config.threads.default_model_options.0.is_empty()
    {
        return Err("local Codex requires approval_required and no model options".into());
    }
    let (_, model) = config
        .threads
        .default_model
        .parts()
        // A worker preset selects its own explicit model before the
        // first thread RPC. Keep the usual default for plain sessions.
        .filter(|(id, _)| *id == name || mode == LocalProfile::Worker)
        .ok_or_else(|| format!("set threads.default_model to {name}/<model>"))?;
    if !Path::new(&profile.binary).is_absolute() {
        return Err("set an absolute binary path to Codex 0.179.0".into());
    }
    let program = executable(&profile.binary)?;
    let user = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let dir = home(profile)?.ok_or("set home to the directory used by the signed-in Codex CLI")?;
    if !dir.is_dir() {
        return Err("the configured Codex home is not a directory".into());
    }
    botd_harness_codex::local_driver(
        ledger.clone(),
        program,
        user.into(),
        dir,
        ModelId(model.to_owned()),
        mode,
    )
    .map_err(|_| "could not initialize the local Codex profile".into())
}
