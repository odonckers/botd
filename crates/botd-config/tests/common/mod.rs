#![allow(dead_code)]

use std::path::Path;

use botd_config::schema::{DefaultValue, KeyDef};
use botd_config::value::{Kind, StrRule};
use botd_config::{Effective, Sources, XdgPaths};

/// Paths rooted in `home`, with no XDG variables set.
pub fn paths_in(home: &Path) -> XdgPaths {
    XdgPaths::resolve(home, |_| None).expect("absolute home")
}

pub fn load(paths: &XdgPaths) -> Result<Effective, botd_config::Error> {
    botd_config::load(&Sources {
        paths,
        project_root: None,
        env: &[],
        flags: &[],
        key_names: None,
    })
}

/// A concrete key for a schema path such as `profiles.<profile>.binary`.
/// The names chosen need no other key to be valid.
pub fn concrete(path: &str) -> String {
    path.replace("<profile>", "claude")
        .replace("<provider>", "mistral")
        .replace("<name>", "local")
        .replace("<context>", "global")
        .replace("<action>", "help")
}

fn string_sample(rule: StrRule, default: Option<&str>) -> String {
    let text = match rule {
        StrRule::Any | StrRule::Secret => "sample",
        StrRule::OneOf(values) => values
            .iter()
            .find(|v| Some(format!("\"{v}\"").as_str()) != default)
            .unwrap(),
        // Two hours, or the shortest the key takes when that is longer.
        StrRule::Duration { min, .. } if min > 2 * 3600 => {
            return format!("\"{}d\"", min.div_ceil(24 * 3600));
        }
        StrRule::Duration { .. } => "2h",
        StrRule::DurationOrEmpty { .. } => "3d",
        // Eight mebibytes, which no size key here has as its default.
        StrRule::Size { .. } => "8MiB",
        StrRule::HostPort => "127.0.0.1:9000",
        StrRule::ModelRef => "claude/opus",
        StrRule::EnvName => "SAMPLE_VAR",
        StrRule::CredentialPath => "/run/secrets/sample",
        StrRule::PathOrEmpty => "~/sample",
        StrRule::NameOrEmpty | StrRule::Name => "chief",
        StrRule::Uuid => "0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7",
        StrRule::MemoryServer => "http://127.0.0.1:4673",
        StrRule::HttpUrl => "http://127.0.0.1:11434/v1",
        StrRule::DatabaseUrl => "postgres://botd@db.example/botd",
    };
    format!("\"{text}\"")
}

/// A valid value for `def` that differs from its default, as canonical TOML.
pub fn sample(def: &KeyDef) -> String {
    let default = match def.default {
        DefaultValue::Toml(toml) => Some(toml),
        _ => None,
    };
    match def.kind {
        Kind::Bool if default == Some("true") => "false".into(),
        Kind::Bool => "true".into(),
        Kind::Integer { .. } => "42".into(),
        Kind::Str(rule) => string_sample(rule, default),
        Kind::List(rule) => format!("[{}]", string_sample(rule, None)),
        Kind::Map(rule) => format!("{{ SAMPLE = {} }}", string_sample(rule, None)),
        Kind::Options => r#"{ effort = "high" }"#.into(),
        Kind::Routes => {
            r#"[{ kind = "bridge", command = ["ssh", "box", "bot", "bridge"] }]"#.into()
        }
        Kind::Notifiers => r#"[{ kind = "command", command = ["notify-me"] }]"#.into(),
        Kind::Binding => r#"["ctrl+k", "g g"]"#.into(),
    }
}

/// Writes `value` to `key` of the `config.toml` at `path`, and says whether
/// the file had to be restricted to its owner.
pub fn set(
    path: &Path,
    key: &str,
    value: &str,
    waiting: impl FnOnce(),
) -> Result<bool, botd_config::Error> {
    let change = botd_config::Change::Set {
        key: key.to_owned(),
        value: value.to_owned(),
    };
    botd_config::apply(botd_config::FileKind::Config, path, &change, None, waiting)
        .map(|applied| applied.restricted)
}

/// Removes `key` from the `config.toml` at `path`, and says whether it held it.
pub fn unset(path: &Path, key: &str, waiting: impl FnOnce()) -> Result<bool, botd_config::Error> {
    let change = botd_config::Change::Unset {
        key: key.to_owned(),
    };
    botd_config::apply(botd_config::FileKind::Config, path, &change, None, waiting)
        .map(|applied| applied.removed)
}
