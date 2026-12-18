//! Provider adapter that runs the agent loop itself, against a model API.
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
//! like any provider process, and killed on interrupt and on close.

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

use botd_provider::domain::ProviderInstanceId;
use botd_provider::{Environment, ProcessLedger, ProviderDriver};

pub use models::Model;
pub use turn::needs_approval as asks_before;

/// The wire format an instance speaks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Api {
    /// Mistral's chat completions API.
    Mistral,
    /// Any OpenAI-compatible chat completions server.
    Openai,
}

impl Api {
    /// The variable the instance's environment carries the API key in.
    pub const fn key_variable(self) -> &'static str {
        match self {
            Self::Mistral => "MISTRAL_API_KEY",
            Self::Openai => "OPENAI_API_KEY",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Mistral => "mistral",
            Self::Openai => "openai",
        }
    }
}

/// What an instance needs to reach its API.
pub struct Settings {
    pub api: Api,
    /// Where requests go, such as `https://api.mistral.ai/v1`.
    pub base_url: String,
    /// The instance's environment: the API key, and the proxy settings.
    pub env: Environment,
    /// A script that gives the `web` tools a `search`.
    pub search: Option<PathBuf>,
    /// Hosts `fetch` may reach although they are local, besides the host
    /// of `base_url`, which it always may.
    pub fetch_allow: Vec<String>,
    /// The credential files of every configured instance, which the file
    /// tools never read or change.
    pub protected_files: Vec<PathBuf>,
    /// The secret values of every configured instance: keys and tokens that
    /// are replaced in whatever a tool brings back. This instance's own key
    /// is always among them.
    pub secrets: Vec<String>,
    /// botd's data folder, under which conversations are kept.
    pub data_dir: PathBuf,
}

/// The driver of one configured API instance. Fails when the settings
/// cannot work, such as a proxy address that is not a URL.
pub fn driver(
    instance: ProviderInstanceId,
    settings: Settings,
    ledger: Arc<ProcessLedger>,
) -> Result<Arc<dyn ProviderDriver>, String> {
    Ok(Arc::new(driver::ApiDriver::new(
        instance, settings, ledger,
    )?))
}

pub use driver::ApiDriver;
