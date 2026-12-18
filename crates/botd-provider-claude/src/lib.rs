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
mod skills;
mod turn;
mod wire;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use botd_provider::domain::ProviderInstanceId;
use botd_provider::{Environment, ProcessLedger, ProviderDriver};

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
