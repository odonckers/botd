//! Single-owner sessions. Keep the CLI outside the selected project,
//! including for a trusted project. Never expose project hooks or an MCP token.
use super::{AccountMode, ModelId, Restricted, Result, runtime::Driver};
use botd_harness::{HarnessDriver, HarnessError, ProcessLedger, domain::ProfileId};
use std::{path::PathBuf, sync::Arc};

/// Explicit opt-ins. The review profile does not retain CLI history.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LocalProfile {
    Ephemeral,
    Retain,
    Review,
    Create,
    Edit,
    Check,
    Chat,
    Task,
    Coordinator,
    Worker,
}

impl LocalProfile {
    fn profile(self) -> ProfileId {
        ProfileId(
            match self {
                Self::Ephemeral => "codex",
                Self::Retain => "codex-history",
                Self::Review => "codex-review",
                Self::Create => "codex-create",
                Self::Edit => "codex-edit",
                Self::Check => "codex-check",
                Self::Chat => "codex-chat",
                Self::Task => "codex-task",
                Self::Coordinator => "codex-coordinator",
                Self::Worker => "codex-worker",
            }
            .into(),
        )
    }
}

/// Create an explicit local profile for the person who signed in to the CLI.
/// Every session checks the CLI version, account and effective restrictions.
pub fn local_driver(
    ledger: Arc<ProcessLedger>,
    program: PathBuf,
    home: PathBuf,
    codex_home: PathBuf,
    model: ModelId,
    mode: LocalProfile,
) -> Result<Arc<dyn HarnessDriver>> {
    if [&program, &home, &codex_home]
        .iter()
        .any(|path| !path.is_absolute())
        || !super::known(&model.0)
    {
        return Err(HarnessError::Unsupported);
    }
    let scratch = tempfile::tempdir().map_err(|_| HarnessError::SessionStopped)?;
    let cwd = scratch
        .path()
        .canonicalize()
        .map_err(|_| HarnessError::SessionStopped)?;
    if cwd.to_str().is_none() {
        return Err(HarnessError::Unsupported);
    }
    let mut launcher = Restricted::owner(ledger, program, cwd, home, codex_home, model.clone());
    launcher.account = AccountMode::Local {
        model,
        mode,
        _scratch: scratch,
    };
    Ok(Arc::new(Driver::new(mode.profile(), Arc::new(launcher))))
}
