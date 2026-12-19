//! Harness adapter that runs the agent loop itself, against a model API.
//!
//! No vendor CLI runs. The adapter keeps each conversation as a JSONL file
//! in botd's data folder, sends it to the model's chat completions API with
//! the user's API key, runs the tools the model calls and loops until the
//! model answers without a tool call, or the turn is interrupted. The loop
//! is modeled on pi's: one small loop, a handful of tools, a short system
//! prompt and nothing hidden.
//!
//! The loop runs as tasks inside the server. Every `bash` command is a child
//! process in a group of its own, recorded in the server's process ledger
//! like any harness process, and killed on interrupt and on close.

mod catalog;
mod conversation;
mod driver;
mod fetch;
mod files;
mod guard;
mod mcp;
mod models;
mod redact;
mod run;
mod session;
mod turn;
mod wire;

use std::path::PathBuf;
use std::sync::Arc;

use botd_harness::domain::ProfileId;
use botd_harness::{Environment, HarnessDriver, ProcessLedger};

pub use models::Model;
pub use turn::needs_approval as asks_before;

/// The wire format a provider's API speaks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Api {
    /// Mistral's chat completions API.
    Mistral,
    /// Any OpenAI-compatible chat completions server.
    Openai,
}

impl Api {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mistral => "mistral",
            Self::Openai => "openai",
        }
    }
}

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
    Ok(Arc::new(driver::BotdDriver::new(
        profile, settings, ledger,
    )?))
}

pub use driver::BotdDriver;
