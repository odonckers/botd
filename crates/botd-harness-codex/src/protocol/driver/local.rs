//! Signed-in text sessions only. Keep the CLI outside the selected project,
//! including for a trusted project. Never expose project hooks or an MCP token.
use super::{AccountMode, ModelId, Restricted, Result, runtime::Driver};
use botd_harness::{HarnessDriver, HarnessError, ProcessLedger, domain::ProfileId};
use std::{path::PathBuf, sync::Arc};

/// Create an explicit local profile for the person who signed in to the CLI.
/// Every session checks the CLI version, account and effective restrictions.
pub fn local_driver(
    ledger: Arc<ProcessLedger>,
    program: PathBuf,
    home: PathBuf,
    codex_home: PathBuf,
    model: ModelId,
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
        _scratch: scratch,
    };
    Ok(Arc::new(Driver::new(
        ProfileId("codex".into()),
        Arc::new(launcher),
    )))
}
