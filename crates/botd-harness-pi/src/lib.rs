//! Harness adapter that drives [pi], a small open coding agent with many
//! providers, through its RPC mode.
//!
//! Each session runs one `pi --mode rpc` process for one thread. The process
//! runs in its own group and is recorded in the server's process ledger, like
//! every harness process. Commands and responses are JSON objects, one per
//! line, correlated by id, with pi's events between them. A turn is a
//! `prompt` that ends at pi's `agent_settled`.
//!
//! pi asks before nothing, so the adapter offers only the `full_access`
//! permission mode. What it can do beyond that is in [`driver`]'s
//! capabilities, and what it keeps pi from is in [`launch`].
//!
//! [pi]: https://github.com/badlogic/pi-mono

mod driver;
mod launch;
mod process;
mod redact;
mod session;
mod transport;
mod turn;
mod wire;

use std::sync::Arc;

use botd_harness::domain::ProfileId;
use botd_harness::{HarnessDriver, ProcessLedger};

pub use driver::Settings;

/// The driver of one configured pi profile. It starts nothing until a probe
/// or a session asks.
pub fn driver(
    profile: ProfileId,
    settings: Settings,
    ledger: Arc<ProcessLedger>,
) -> Arc<dyn HarnessDriver> {
    Arc::new(driver::PiDriver::new(profile, settings, ledger))
}
