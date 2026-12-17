//! Provider adapter that drives the Claude Code CLI.
//!
//! Each session runs one `claude -p` process in stream-json mode for one
//! thread, speaks its control protocol on stdin and stdout, and maps what it
//! writes to normalized [`ProviderEvent`](botd_provider::ProviderEvent)s.
//! The process runs in its own group and is recorded in the server's process
//! ledger, like every provider process.

mod cli;
mod driver;
mod session;
mod turn;
mod wire;

#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use botd_provider::domain::ProviderInstanceId;
use botd_provider::{ProcessLedger, ProviderDriver};

/// The whole environment of an instance's processes: the child gets these
/// variables and no others.
#[derive(Clone, Default)]
pub struct Environment {
    /// Variables the server passes on from its own environment without the
    /// user naming them, such as `PATH` and `HOME`. A variable that would
    /// tie the child to a parent agent session is removed from these.
    pub inherited: Vec<(OsString, OsString)>,
    /// Variables the instance's configuration sets or names. The child gets
    /// each as written, even one a parent session also uses, and each
    /// replaces an inherited variable of the same name.
    pub configured: Vec<(OsString, OsString)>,
}

/// The driver of one configured Claude Code instance.
///
/// `program` is the absolute path of the `claude` executable. The ledger
/// records every process the instance starts.
pub fn driver(
    instance: ProviderInstanceId,
    program: PathBuf,
    env: &Environment,
    ledger: Arc<ProcessLedger>,
) -> Arc<dyn ProviderDriver> {
    Arc::new(driver::ClaudeDriver::new(instance, program, env, ledger))
}
