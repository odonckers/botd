//! The driver of one configured API profile.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_harness::domain::{
    Enforcement, Feature, HarnessCapabilities, PermissionMode, ProfileId, Steering,
    ThreadsPerSession,
};
use botd_harness::{
    BoxFuture, HarnessDriver, HarnessError, OpenSession, Probe, ProcessLedger,
    SESSION_EVENT_BUFFER, Session,
};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use tokio::sync::mpsc;

use crate::fetch::{self, Allow, Fetcher};
use crate::guard::Guard;
use crate::models::{self, Model};
use crate::redact::Redactor;
use crate::session::BotdSession;
use crate::{Api, Settings};

/// The API key. It prints as nothing, so no log line can carry it.
#[derive(Clone)]
pub struct Key(String);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(<redacted>)")
    }
}

impl Key {
    /// The header value, marked sensitive so the HTTP stack keeps it out of
    /// its own logs too.
    pub fn header(&self) -> Result<HeaderValue, String> {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.0))
            .map_err(|_| "the API key is not a valid header value".to_owned())?;
        value.set_sensitive(true);
        Ok(value)
    }
}

/// Everything a session of the profile shares.
pub struct Config {
    pub profile: String,
    pub api: Api,
    pub base_url: String,
    pub key: Option<Key>,
    /// The key goes only on requests to the model's API, never on a fetch.
    pub client: reqwest::Client,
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
    pub fn model<'a>(&'a self, asked: &'a str) -> Result<&'a str, String> {
        if asked != crate::DEFAULT_MODEL {
            return Ok(asked);
        }
        self.default_model.as_deref().ok_or_else(|| {
            format!(
                "no model was named: name one as `{}/<model>`, or set `model` in the profile's provider",
                self.profile
            )
        })
    }

    pub fn url(&self, route: &str) -> String {
        format!("{}/{route}", self.base_url.trim_end_matches('/'))
    }

    /// A POST to the model's API, with the key.
    pub fn post(&self, route: &str) -> Result<reqwest::RequestBuilder, String> {
        let mut request = self.client.post(self.url(route));
        if let Some(key) = &self.key {
            request = request.header(AUTHORIZATION, key.header()?);
        }
        Ok(request)
    }
}

pub struct BotdDriver {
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

impl BotdDriver {
    pub fn new(
        profile: ProfileId,
        settings: Settings,
        ledger: Arc<ProcessLedger>,
    ) -> Result<Self, String> {
        let env = settings.env.child_env();
        let key = settings.key.filter(|k| !k.is_empty()).map(Key);
        // A key the profile's environment also holds is still kept from tools.
        let tool_env = env
            .iter()
            .filter(|(_, value)| {
                key.as_ref()
                    .is_none_or(|k| value.to_str() != Some(k.0.as_str()))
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
                .chain(key.iter().map(|k| k.0.as_str())),
        );
        Ok(Self {
            capabilities: capabilities(),
            config: Arc::new(Config {
                profile: profile.0.clone(),
                api: settings.api,
                base_url: settings.base_url,
                key,
                client,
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
        let mut request = self.config.client.get(self.config.url("models"));
        if let Some(key) = &self.config.key {
            request = request.header(AUTHORIZATION, key.header()?);
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("listing models: {}", e.without_url()))?;
        if !response.status().is_success() {
            return Err(format!(
                "listing models: the server answered {}",
                response.status()
            ));
        }
        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|e| format!("listing models: {}", e.without_url()))?;
        Ok(models::from_reply(self.config.api, &body, hidden))
    }

    fn needs_key(&self) -> bool {
        self.config.api == Api::Mistral && self.config.key.is_none()
    }
}

impl HarnessDriver for BotdDriver {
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
            let version = self.config.api.name().to_owned();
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
                runtime: Box::new(BotdSession::new(Arc::clone(&self.config), request, tx)),
                events: rx,
            })
        })
    }
}
