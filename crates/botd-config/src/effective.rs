//! The effective configuration, and the live copy a long-running process holds.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use toml_edit::Value;

use crate::build::{Config, ProjectSettings, build_config};
use crate::error::{Diagnostic, Error, Origin};
use crate::load::{Entries, KeyPath, dotted, parse_key, resolve};
use crate::schema::{Applies, CONFIG, DefaultValue, KeyDef};
use crate::value::REDACTED;

/// How a key's value is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// The value as TOML.
    Toml(String),
    /// A value the schema marks secret: its shape and names, with every value
    /// shown as [`REDACTED`]. Not TOML.
    Redacted(String),
    /// The key is unset and its default is described, not a fixed value.
    Described(&'static str),
}

/// One key's effective value and the layer it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub key: String,
    pub value: Shown,
    pub origin: Origin,
    /// The key's declaration in the schema.
    pub def: &'static KeyDef,
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.value {
            Shown::Toml(v) | Shown::Redacted(v) => {
                write!(f, "{} = {v}  # {}", self.key, self.origin)
            }
            Shown::Described(d) => write!(f, "{}  # default: {d}", self.key),
        }
    }
}

/// The merged, validated configuration, and the layer each value came from.
#[derive(Debug, Clone)]
pub struct Effective {
    pub config: Config,
    /// The project file's scripts and worktree setup, when it was read and valid.
    pub project: Option<ProjectSettings>,
    /// Why the project file was ignored, when it was.
    pub project_rejected: Vec<Diagnostic>,
    entries: Entries,
}

impl Effective {
    pub(crate) fn build(
        entries: Entries,
        project: Option<ProjectSettings>,
        project_rejected: Vec<Diagnostic>,
    ) -> Result<Self, Vec<Diagnostic>> {
        let config = build_config(&entries)?;
        Ok(Self {
            config,
            project,
            project_rejected,
            entries,
        })
    }

    /// The effective value of a `config.toml` key and the layer it came from.
    pub fn get(&self, key: &str) -> Result<Setting, Diagnostic> {
        let path = parse_key(key)?;
        let def = resolve(&CONFIG, &path).map_err(|problem| Diagnostic {
            origin: Origin::Argument,
            key: Some(key.to_owned()),
            problem,
        })?;
        Ok(self.setting(&path, def))
    }

    /// Every key some layer set, in key order, with the layer it came from.
    /// Includes the entries of map tables, such as `profiles.work.binary`,
    /// which [`Node::keys`](crate::schema::Node::keys) shows only by placeholder.
    pub fn settings(&self) -> impl Iterator<Item = Setting> + '_ {
        self.entries.keys().filter_map(|path| {
            let def = resolve(&CONFIG, path).ok()?;
            Some(self.setting(path, def))
        })
    }

    fn setting(&self, path: &KeyPath, def: &'static KeyDef) -> Setting {
        let key = dotted(path);
        if let Some(entry) = self.entries.get(path) {
            return Setting {
                key,
                value: shown(def, &entry.value),
                origin: entry.origin.clone(),
                def,
            };
        }
        let value = match def.default {
            DefaultValue::Toml(toml) => toml
                .parse::<Value>()
                .map_or_else(|_| Shown::Toml(toml.to_owned()), |v| shown(def, &v)),
            DefaultValue::Described(text) => Shown::Described(text),
            DefaultValue::Required => Shown::Described("required"),
        };
        Setting {
            key,
            value,
            origin: Origin::Default,
            def,
        }
    }
}

/// How a value of `def` is shown: as TOML, or redacted when the schema marks
/// its values secret. The only way a value leaves an [`Effective`] as text.
fn shown(def: &KeyDef, value: &Value) -> Shown {
    if def.kind.holds_secrets() {
        Shown::Redacted(redacted(value))
    } else {
        Shown::Toml(canonical(value))
    }
}

/// A value with its tables' names kept and everything else [`REDACTED`].
fn redacted(value: &Value) -> String {
    match value {
        Value::InlineTable(t) if t.is_empty() => "{}".to_owned(),
        Value::InlineTable(t) => {
            let fields: Vec<String> = t
                .iter()
                .map(|(k, v)| format!("{} = {}", dotted(&[k.to_owned()]), redacted(v)))
                .collect();
            format!("{{ {} }}", fields.join(", "))
        }
        Value::Array(a) => {
            let items: Vec<String> = a.iter().map(redacted).collect();
            format!("[{}]", items.join(", "))
        }
        _ => REDACTED.to_owned(),
    }
}

/// A value as TOML, formatted the same way whatever the file's formatting was.
pub(crate) fn canonical(value: &Value) -> String {
    fn rebuild(value: &Value) -> Value {
        match value {
            Value::String(s) => Value::from(s.value().as_str()),
            Value::Integer(n) => Value::from(*n.value()),
            Value::Float(x) => Value::from(*x.value()),
            Value::Boolean(b) => Value::from(*b.value()),
            Value::Datetime(d) => Value::from(*d.value()),
            Value::Array(a) => {
                let mut array: toml_edit::Array = a.iter().map(rebuild).collect();
                array.fmt();
                Value::Array(array)
            }
            Value::InlineTable(t) => {
                let mut table: toml_edit::InlineTable =
                    t.iter().map(|(k, v)| (k, rebuild(v))).collect();
                table.fmt();
                Value::InlineTable(table)
            }
        }
    }
    rebuild(value).to_string().trim().to_owned()
}

/// The configuration a long-running process holds. Readers get one
/// consistent version; a reload replaces it as a whole or not at all.
///
/// Each key is marked boot or live in the schema, and each has its own
/// accessor. Read a boot key from [`for_boot_keys`](Self::for_boot_keys), the
/// configuration the process started with, once. Read a live key from
/// [`for_live_keys`](Self::for_live_keys) each time it is used. A reload
/// publishes the whole new file, boot keys included, so a boot key read from
/// `for_live_keys` may be a value the process is not running with: that read
/// is a bug.
#[derive(Debug)]
pub struct LiveConfig {
    boot: Arc<Effective>,
    current: RwLock<Arc<Effective>>,
}

impl LiveConfig {
    pub fn new(effective: Effective) -> Self {
        let boot = Arc::new(effective);
        Self {
            current: RwLock::new(boot.clone()),
            boot,
        }
    }

    /// The configuration the process started with. Read boot keys only from here.
    pub fn for_boot_keys(&self) -> Arc<Effective> {
        self.boot.clone()
    }

    /// The latest valid configuration. Read live keys only from here: its
    /// boot keys may wait for a restart.
    pub fn for_live_keys(&self) -> Arc<Effective> {
        self.current
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Publishes the result of a fresh [`load`](crate::load()) as a whole, and
    /// returns the keys marked boot whose effective value differs from the
    /// one the process started with: those wait for a restart. A key written
    /// at the value it already had is not pending. On an error nothing
    /// changes and the last valid configuration stays current.
    pub fn reload(&self, next: Result<Effective, Error>) -> Result<Vec<String>, Error> {
        let next = next?;
        let paths: BTreeSet<&KeyPath> = self
            .boot
            .entries
            .keys()
            .chain(next.entries.keys())
            .collect();
        let pending = paths
            .into_iter()
            .filter(|path| resolve(&CONFIG, path).is_ok_and(|def| def.applies == Applies::Boot))
            .filter(|path| boot_value(&self.boot.config, path) != boot_value(&next.config, path))
            .map(|path| dotted(path))
            .collect();
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(next);
        Ok(pending)
    }
}

/// The effective value of a key marked boot, as the built configuration
/// holds it, so a default and the same value written out compare equal.
/// `None` when the key's map entry does not exist, or for a key not marked
/// boot.
fn boot_value(config: &Config, path: &KeyPath) -> Option<String> {
    let parts: Vec<&str> = path.iter().map(String::as_str).collect();
    let host = |name: &str| config.hosts.get(name).map(|h| &h.settings);
    Some(match parts[..] {
        ["server", "listen"] => format!("{:?}", config.server.listen),
        ["server", "name"] => config.server.name.clone(),
        ["store", "durability"] => format!("{:?}", config.store.durability),
        ["store", "database"] => format!("{:?}", config.store.database),
        ["store", "postgres_bin"] => format!("{:?}", config.store.postgres_bin),
        ["tui", "rex"] => format!("{:?}", config.tui.rex),
        ["profiles", name, "harness"] => format!("{:?}", config.profiles.get(name)?.harness),
        ["profiles", name, "provider"] => {
            format!("{:?}", config.profiles.get(name)?.settings.provider)
        }
        ["providers", name, "api"] => format!("{:?}", config.providers.get(name)?.api),
        ["providers", name, "base_url"] => format!("{:?}", config.providers.get(name)?.base_url),
        ["providers", name, "model"] => config.providers.get(name)?.settings.model.clone(),
        ["providers", name, "key_file"] => {
            format!(
                "{:?}",
                config
                    .providers
                    .get(name)?
                    .settings
                    .key_file
                    .as_ref()
                    .map(crate::value::CredentialPath::as_str)
            )
        }
        ["profiles", name, "search"] => {
            format!(
                "{:?}",
                config
                    .profiles
                    .get(name)?
                    .settings
                    .search
                    .get()
                    .map(crate::value::CredentialPath::as_str)
            )
        }
        ["profiles", name, "fetch_allow"] => {
            format!("{:?}", config.profiles.get(name)?.settings.fetch_allow)
        }
        ["hosts", name, "routes"] => format!("{:?}", config.hosts.get(name)?.routes),
        ["hosts", name, "default"] => host(name)?.default.to_string(),
        ["hosts", name, "autostart"] => host(name)?.autostart.to_string(),
        ["memory", "server"] => format!("{:?}", config.memory.server),
        ["botmemd", "citation_weight"] => config.botmemd.citation_weight.get().to_string(),
        ["botmemd", "citation_half_life"] => format!("{:?}", config.botmemd.citation_half_life),
        ["botmemd", "recent_window"] => format!("{:?}", config.botmemd.recent_window),
        ["botmemd", "due_window"] => format!("{:?}", config.botmemd.due_window),
        ["botmemd", "search_chars"] => config.botmemd.search_chars.to_string(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key the schema marks boot has a value in [`boot_value`], so a
    /// boot key added to the schema cannot go unreported on reload.
    #[test]
    fn every_boot_key_has_an_effective_value() {
        // One provider, so its keys have an entry to read.
        let mut entries = Entries::new();
        entries.insert(
            vec![
                "providers".to_owned(),
                "mistral".to_owned(),
                "api".to_owned(),
            ],
            crate::load::Entry {
                value: toml_edit::Value::from("mistral"),
                origin: crate::error::Origin::Default,
            },
        );
        let config = build_config(&entries).expect("defaults build");
        let boot: Vec<String> = CONFIG
            .keys()
            .into_iter()
            .filter(|(_, def)| def.applies == Applies::Boot)
            .map(|(path, _)| {
                path.replace("<profile>", "claude")
                    .replace("<provider>", "mistral")
                    .replace("<name>", "local")
            })
            .collect();
        assert!(boot.len() >= 7, "{boot:?}");
        for key in boot {
            let path = parse_key(&key).expect("a dotted key");
            assert!(boot_value(&config, &path).is_some(), "{key}");
        }
    }
}
