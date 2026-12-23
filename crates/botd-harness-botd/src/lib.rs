//! Harness adapter that runs botd-loop, botd's own agent loop, against a
//! model API.
//!
//! No vendor CLI runs. The adapter keeps each conversation as a botd-loop
//! conversation file in botd's data folder, and runs each turn with
//! [`botd_loop::run_turn`]. What ties the loop to botd is here: the harness
//! driver and session, the tools and their kinds, the system prompt and
//! skills, botd's tool endpoint, approvals through the decision queue, and
//! the process ledger.
//!
//! The loop runs as tasks inside the server. Every `bash` command is a child
//! process in a group of its own, recorded in the server's process ledger
//! like any harness process, and killed on interrupt and on close.

mod catalog;
mod conversations;
mod driver;
mod mcp;
mod run;
mod session;
pub mod text;
mod turn;

use std::path::PathBuf;
use std::sync::Arc;

use botd_harness::domain::ProfileId;
use botd_harness::{Environment, HarnessDriver, ProcessLedger};

pub use botd_loop::{Api, Model};
pub use turn::needs_approval as asks_before;

/// What a `botd` profile needs to reach its provider.
pub struct Settings {
    /// The provider's wire format.
    pub api: Api,
    /// Where the provider takes requests, such as `https://api.mistral.ai/v1`.
    pub base_url: String,
    /// The provider's API key, from its `key_file`. `None` for a server
    /// that needs none.
    pub key: Option<String>,
    /// The profile's environment: the proxy settings, and what `bash` and
    /// `search` get.
    pub env: Environment,
    /// A script that gives the `web` tools a `search`.
    pub search: Option<PathBuf>,
    /// Hosts `fetch` may reach although they are local, besides the host
    /// of `base_url`, which it always may.
    pub fetch_allow: Vec<String>,
    /// The credential files of every configured profile, which the file
    /// tools never read or change.
    pub protected_files: Vec<PathBuf>,
    /// The secret values of every configured profile: keys and tokens that
    /// are replaced in whatever a tool brings back. This profile's own key
    /// is always among them.
    pub secrets: Vec<String>,
    /// botd's data folder, under which conversations are kept.
    pub data_dir: PathBuf,
    /// The model a thread runs on when it asks for [`DEFAULT_MODEL`]: the
    /// provider's `model`. `None` when the provider names none.
    pub default_model: Option<String>,
}

/// The model id a thread asks for when it names none.
pub const DEFAULT_MODEL: &str = "default";

/// The driver of one configured `botd` profile. Fails when the settings
/// cannot work, such as a proxy address that is not a URL.
pub fn driver(
    profile: ProfileId,
    settings: Settings,
    ledger: Arc<ProcessLedger>,
) -> Result<Arc<dyn HarnessDriver>, String> {
    Ok(Arc::new(driver::LoopDriver::new(
        profile, settings, ledger,
    )?))
}

pub use driver::LoopDriver;
