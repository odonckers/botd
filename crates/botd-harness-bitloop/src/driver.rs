//! The driver of one configured API profile.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bitloop::{Api, Key, Model, Provider};
use bitloop_tools::fetch::{self, Allow, Fetcher};
use bitloop_tools::guard::Guard;
use bitloop_tools::redact::Redactor;
use botd_harness::domain::{
    Enforcement, Feature, HarnessCapabilities, PermissionMode, ProfileId, Steering,
    ThreadsPerSession,
};
use botd_harness::{
    BoxFuture, HarnessDriver, HarnessError, OpenSession, Probe, ProcessLedger,
    SESSION_EVENT_BUFFER, Session,
};
use tokio::sync::mpsc;

use crate::Settings;
use crate::session::BitloopSession;

/// Everything a session of the profile shares.
pub struct Config {
    pub profile: String,
    /// The model's API. Its key goes only on requests to it, never on a
    /// fetch.
    pub provider: Provider,
    /// For botd's own tool endpoint, which is on this machine and gets the
    /// thread's bearer token. It never goes through the profile's proxy,
    /// which would see the token.
    pub mcp_client: reqwest::Client,
    /// `fetch`'s own client, which reaches the internet and not this
    /// machine.
    pub fetcher: Fetcher,
    /// What the file tools may not touch.
    pub guard: Guard,
    /// Every configured secret, which no tool output may carry to the model.
    pub redactor: Redactor,
    /// What `bash` and `search` get: the profile's environment, less the key.
    pub tool_env: Vec<(OsString, OsString)>,
    pub search: Option<PathBuf>,
    /// The provider's `model`, which a thread that asks for
    /// [`crate::DEFAULT_MODEL`] runs on.
    pub default_model: Option<String>,
    pub data_dir: PathBuf,
    pub ledger: Arc<ProcessLedger>,
}

impl Config {
    /// The model to send for `asked`: the provider's `model` when the thread
    /// asked for [`crate::DEFAULT_MODEL`], else `asked` itself.
    pub fn model(&self, asked: &str) -> Result<String, String> {
        if asked != crate::DEFAULT_MODEL {
            return Ok(asked.to_owned());
        }
        self.default_model.clone().ok_or_else(|| {
            format!(
                "no model was named: name one as `{}/<model>`, or set `model` in the profile's provider",
                self.profile
            )
        })
    }
}

pub struct BitloopDriver {
    profile: ProfileId,
    capabilities: HarnessCapabilities,
    config: Arc<Config>,
}

/// What botd can say an API profile has. Permission modes are enforced by
/// botd's own loop, which asks before it acts. `auto` is not offered: it
/// means a harness's own judgement of what to ask, and there is none.
pub fn capabilities() -> HarnessCapabilities {
    HarnessCapabilities {
        permission_modes: BTreeSet::from([
            PermissionMode::ApprovalRequired,
            PermissionMode::AutoAcceptEdits,
            PermissionMode::FullAccess,
        ]),
        enforcement: Enforcement::ClientBoundary,
        threads_per_session: ThreadsPerSession::One,
        steering: Steering::TextOnly,
        features: BTreeSet::from([
            Feature::Resume,
            Feature::LiveModelSwitch,
            Feature::Interrupt,
            Feature::Rollback,
            Feature::Fork,
            Feature::Compact,
            Feature::CommandApproval,
            Feature::McpTools,
        ]),
    }
}

impl BitloopDriver {
    pub fn new(
        profile: ProfileId,
        settings: Settings,
        ledger: Arc<ProcessLedger>,
    ) -> Result<Self, String> {
        let env = settings.env.child_env();
        let key = settings.key.and_then(Key::new);
        // A key the profile's environment also holds is still kept from tools.
        let tool_env = env
            .iter()
            .filter(|(_, value)| {
                key.as_ref()
                    .is_none_or(|k| value.to_str() != Some(k.secret()))
            })
            .cloned()
            .collect();
        let lookup = |names: [&str; 2]| {
            env.iter()
                .find(|(n, v)| names.iter().any(|x| n == x) && !v.is_empty())
                .and_then(|(_, v)| v.to_str())
                .map(str::to_owned)
        };
        let proxy_url =
            lookup(["HTTPS_PROXY", "https_proxy"]).or_else(|| lookup(["HTTP_PROXY", "http_proxy"]));
        let no_proxy = lookup(["NO_PROXY", "no_proxy"]).unwrap_or_default();
        let builder = || -> Result<reqwest::ClientBuilder, String> {
            let mut builder = reqwest::Client::builder()
                .user_agent(concat!("botd/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(120))
                .no_proxy();
            if let Some(url) = &proxy_url {
                let proxy = reqwest::Proxy::all(url)
                    .map_err(|e| format!("the profile's proxy setting is not a URL: {e}"))?
                    .no_proxy(reqwest::NoProxy::from_string(&no_proxy));
                builder = builder.proxy(proxy);
            }
            Ok(builder)
        };
        let client = builder()?
            .build()
            .map_err(|e| format!("the HTTP client could not start: {e}"))?;
        // `fetch` may reach what the profile's own API is at, which is
        // often a server on this machine, and what the user listed.
        let allow = Allow::new(
            settings
                .fetch_allow
                .iter()
                .cloned()
                .chain(fetch::host_of(&settings.base_url)),
        );
        let fetcher = Fetcher::new(
            builder()?,
            allow,
            proxy_url.as_deref().and_then(fetch::host_of),
        )?;
        let mcp_client = reqwest::Client::builder()
            .user_agent(concat!("botd/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(120))
            .no_proxy()
            .build()
            .map_err(|e| format!("the HTTP client could not start: {e}"))?;
        let redactor = Redactor::new(
            settings
                .secrets
                .iter()
                .map(String::as_str)
                .chain(key.iter().map(Key::secret)),
        );
        Ok(Self {
            capabilities: capabilities(),
            config: Arc::new(Config {
                profile: profile.0.clone(),
                provider: Provider::new(settings.api, settings.base_url, key, client),
                fetcher,
                guard: Guard::new(&settings.protected_files),
                redactor,
                mcp_client,
                tool_env,
                search: settings.search,
                default_model: settings.default_model.filter(|m| !m.is_empty()),
                data_dir: settings.data_dir,
                ledger,
            }),
            profile,
        })
    }

    /// The models the API lists, less `hidden`. The driver interface has no
    /// call for a model list yet, so nothing in botd asks for this.
    pub async fn models(&self, hidden: &[String]) -> Result<Vec<Model>, String> {
        self.config.provider.models(hidden).await
    }

    fn needs_key(&self) -> bool {
        self.config.provider.api() == Api::Mistral && self.config.provider.key().is_none()
    }
}

impl HarnessDriver for BitloopDriver {
    fn profile(&self) -> &ProfileId {
        &self.profile
    }

    fn capabilities(&self) -> &HarnessCapabilities {
        &self.capabilities
    }

    /// Passive: it checks for the key and sends nothing. A server that is
    /// down shows when a turn runs.
    fn probe(&self) -> BoxFuture<'_, Probe> {
        Box::pin(async move {
            let version = self.config.provider.api().name().to_owned();
            if self.needs_key() {
                Probe::SignInRequired { version }
            } else {
                Probe::Ready { version }
            }
        })
    }

    fn open_session(&self, request: OpenSession) -> BoxFuture<'_, Result<Session, HarnessError>> {
        Box::pin(async move {
            if self.needs_key() {
                return Err(HarnessError::SignInRequired);
            }
            let (tx, rx) = mpsc::channel(SESSION_EVENT_BUFFER);
            Ok(Session {
                runtime: Box::new(BitloopSession::new(Arc::clone(&self.config), request, tx)),
                events: rx,
            })
        })
    }
}
