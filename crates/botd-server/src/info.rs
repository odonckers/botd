//! What `describe_server` answers, and how a model is chosen from the
//! settings that name one.
//!
//! The registered instances never change while the server runs. The
//! defaults a new thread takes and the default bot are keys of the
//! configuration that do, so the answer is kept where a reload can replace
//! them.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use botd_config::Config;
use botd_config::value::{ModelOptions, ModelRef, OptionValue, PermissionMode as ModeValue};
use botd_domain::{DaemonName, ModelId, ModelSelection, PermissionMode, ProviderInstanceId};
use botd_engine::{Identity, ProviderDriver};
use botd_protocol::{ProviderInfo, ServerInfo, ThreadDefaults};

/// The model id a server asks for when neither the client nor
/// `threads.default_model` names one: the provider CLI's own default.
pub const DEFAULT_MODEL: &str = "default";

/// The answer of `describe_server`, shared by the connections and the
/// reloads of the configuration.
#[derive(Clone)]
pub(crate) struct Info(Arc<Mutex<ServerInfo>>);

impl Info {
    pub(crate) fn new(info: ServerInfo) -> Self {
        Self(Arc::new(Mutex::new(info)))
    }

    pub(crate) fn get(&self) -> ServerInfo {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Takes the keys of `config` that can change while the server runs.
    pub(crate) fn reload(&self, config: &Config) {
        let mut info = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        info.defaults = defaults(config, &info.providers);
        info.default_bot = default_bot(config);
    }
}

/// Who this daemon is: the name `[server] name` gives, or the machine's host
/// name when it gives none, and the account that runs the server as the
/// person the daemon's owner is.
pub(crate) fn identity(config: &Config) -> Identity {
    let daemon = match config.server.name.as_str() {
        "" => DaemonName::from_host(&rustix::system::uname().nodename().to_string_lossy()),
        // A name that is not tidy is tidied, as the host name is, and the
        // server starts all the same.
        name => DaemonName::tidied(name),
    };
    let account = ["USER", "LOGNAME"]
        .iter()
        .find_map(|var| std::env::var(var).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    Identity::new(daemon, &account)
}

/// What `describe_server` answers when the server starts.
pub(crate) fn server_info(
    config: &Config,
    identity: &Identity,
    drivers: &[Arc<dyn ProviderDriver>],
    asks: &Path,
) -> ServerInfo {
    let name = identity.daemon().to_string();
    let providers: Vec<ProviderInfo> = drivers
        .iter()
        .map(|d| ProviderInfo {
            instance: d.instance().clone(),
            capabilities: d.capabilities().clone(),
        })
        .collect();
    ServerInfo {
        name,
        defaults: defaults(config, &providers),
        providers,
        asks: asks.to_string_lossy().into_owned(),
        default_bot: default_bot(config),
    }
}

/// `bots.default`, which is empty when no bot is the default.
fn default_bot(config: &Config) -> Option<String> {
    let name = config.bots.default.as_str();
    (!name.is_empty()).then(|| name.to_owned())
}

/// The settings a new thread takes from `[threads]`, over the first
/// registered instance and the provider's own model.
fn defaults(config: &Config, providers: &[ProviderInfo]) -> ThreadDefaults {
    let threads = &config.threads;
    resolve_model(
        &Choice {
            model: Some(&threads.default_model),
            options: Some(&threads.default_model_options),
            permission_mode: Some(&threads.permission_mode),
        },
        &ThreadDefaults {
            provider: providers.first().map(|p| p.instance.clone()),
            model: ModelSelection {
                model: ModelId(DEFAULT_MODEL.to_owned()),
                options: BTreeMap::new(),
            },
            permission_mode: PermissionMode::ApprovalRequired,
        },
    )
}

/// The keys that choose a model, each of which may be left unsaid.
pub(crate) struct Choice<'a> {
    pub(crate) model: Option<&'a ModelRef>,
    pub(crate) options: Option<&'a ModelOptions>,
    pub(crate) permission_mode: Option<&'a ModeValue>,
}

/// What `choice` says, and for each key it leaves unsaid, what `fallback`
/// has. An empty model is unsaid.
pub(crate) fn resolve_model(choice: &Choice<'_>, fallback: &ThreadDefaults) -> ThreadDefaults {
    let (provider, model) = match choice.model.and_then(ModelRef::parts) {
        Some((instance, model)) => (Some(ProviderInstanceId(instance.to_owned())), model),
        None => (fallback.provider.clone(), fallback.model.model.0.as_str()),
    };
    ThreadDefaults {
        provider,
        model: ModelSelection {
            model: ModelId(model.to_owned()),
            options: choice
                .options
                .map_or_else(|| fallback.model.options.clone(), model_options),
        },
        permission_mode: choice
            .permission_mode
            .map_or(fallback.permission_mode, |mode| permission_mode(*mode)),
    }
}

/// Model options as the engine takes them, every value as text.
fn model_options(options: &ModelOptions) -> BTreeMap<String, String> {
    options
        .0
        .iter()
        .map(|(k, v)| {
            let v = match v {
                OptionValue::Str(s) => s.clone(),
                OptionValue::Bool(b) => b.to_string(),
                OptionValue::Int(n) => n.to_string(),
                OptionValue::Float(x) => x.to_string(),
            };
            (k.clone(), v)
        })
        .collect()
}

/// The permission mode a configuration value names.
pub(crate) fn permission_mode(value: ModeValue) -> PermissionMode {
    serde_json::from_value::<PermissionMode>(serde_json::Value::from(value.as_str()))
        .unwrap_or(PermissionMode::ApprovalRequired)
}

#[cfg(test)]
mod tests {
    use botd_config::value::Scalar as _;

    use super::*;

    fn fallback() -> ThreadDefaults {
        ThreadDefaults {
            provider: Some(ProviderInstanceId("claude".to_owned())),
            model: ModelSelection {
                model: ModelId("default".to_owned()),
                options: BTreeMap::from([("effort".to_owned(), "low".to_owned())]),
            },
            permission_mode: PermissionMode::ApprovalRequired,
        }
    }

    fn model(text: &str) -> ModelRef {
        ModelRef::parse_str(text).unwrap()
    }

    #[test]
    fn a_key_left_unsaid_is_what_the_fallback_has() {
        let said = Choice {
            model: None,
            options: None,
            permission_mode: None,
        };
        assert_eq!(resolve_model(&said, &fallback()), fallback());
        // An empty model is unsaid too, and the options still follow it.
        let empty = model("");
        let said = Choice {
            model: Some(&empty),
            options: None,
            permission_mode: None,
        };
        assert_eq!(resolve_model(&said, &fallback()), fallback());
    }

    #[test]
    fn a_model_names_its_instance_and_keeps_the_options_it_does_not_say() {
        let named = model("codex/gpt");
        let said = Choice {
            model: Some(&named),
            options: None,
            permission_mode: None,
        };
        let chosen = resolve_model(&said, &fallback());
        assert_eq!(
            chosen.provider,
            Some(ProviderInstanceId("codex".to_owned()))
        );
        assert_eq!(chosen.model.model, ModelId("gpt".to_owned()));
        assert_eq!(chosen.model.options, fallback().model.options);
    }
}
