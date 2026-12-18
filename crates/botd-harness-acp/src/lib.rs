//! Harness adapter that drives any [Agent Client Protocol] agent.
//!
//! Each session runs one agent process for one thread and speaks ACP, JSON-RPC
//! 2.0 over its standard input and output, one object per line. The process
//! runs in its own group and is recorded in the server's process ledger, like
//! every harness process.
//!
//! What an agent can do is learned from the agent, never assumed: the driver
//! starts it once when the profile is built, reads its `initialize` answer
//! and the session it opens, and derives the profile's capabilities from
//! them. A small table in [`profile`] holds what ACP does not say, for the
//! agents botd knows by name, Mistral Vibe first. Any other agent gets only
//! what plain ACP gives.
//!
//! [Agent Client Protocol]: https://agentclientprotocol.com

mod agent_process;
pub mod agents;
mod driver;
mod files;
mod session;
mod transport;
mod turn;
mod wire;

use std::sync::Arc;

use botd_harness::HarnessDriver;
use botd_harness::ProcessLedger;
use botd_harness::domain::ProfileId;

pub use driver::Settings;

/// The driver of one configured ACP agent profile.
///
/// Starts the agent once to ask what it can do, so it waits for the agent for
/// at most ten seconds. An agent that is not installed, not signed in or
/// not an ACP agent still gets a driver, whose capabilities say how little is
/// known. Fails when the settings cannot work, such as a `home` for an agent
/// botd knows no home variable for.
pub async fn driver(
    profile: ProfileId,
    settings: Settings,
    ledger: Arc<ProcessLedger>,
) -> Result<Arc<dyn HarnessDriver>, String> {
    Ok(Arc::new(
        driver::AcpDriver::new(profile, settings, ledger).await?,
    ))
}
