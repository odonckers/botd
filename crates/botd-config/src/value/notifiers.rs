//! The `[notify] notifiers` array: where the server sends what waits on
//! you when no front end is in use.

use std::net::IpAddr;

use toml_edit::Value;

use super::{
    ConfigValue, CredentialPath, EnvName, Kind, NotificationEvent, Scalar, StrRule, expected,
};

/// Where a webhook's signing secret comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretSource {
    /// A file that holds the secret.
    File(CredentialPath),
    /// The server's own environment variable of this name.
    Env(EnvName),
}

/// How a notifier delivers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifierKind {
    /// The operating system's own notifications.
    System,
    /// A program that gets the notification as JSON on standard input.
    Command { command: Vec<String> },
    /// An HTTP `POST` of the notification's JSON.
    Webhook {
        url: String,
        secret: Option<SecretSource>,
    },
}

/// One entry of `[notify] notifiers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notifier {
    /// The events it takes. `None` means every event `[notify] events` names.
    pub events: Option<Vec<NotificationEvent>>,
    pub kind: NotifierKind,
}

/// The notifiers, tried in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notifiers(pub Vec<Notifier>);

/// The keys of one notifier table: name, type, the kinds that use it, meaning.
pub const NOTIFIER_KEYS: &[(&str, Kind, &str, &str)] = &[
    (
        "kind",
        Kind::Str(StrRule::OneOf(&["system", "command", "webhook"])),
        "all",
        "`system`, `command` or `webhook`.",
    ),
    (
        "events",
        Kind::List(StrRule::OneOf(NotificationEvent::ALL)),
        "all",
        "The events this notifier takes, from the `events` of `[notify]`. Absent means all of them.",
    ),
    (
        "command",
        Kind::List(StrRule::Any),
        "`command`",
        "The program and its arguments, run with no shell. The notification is JSON on its standard input, and it must exit 0 within 10 seconds. A first item that starts with `~/` is under your home folder.",
    ),
    (
        "url",
        Kind::Str(StrRule::HttpUrl),
        "`webhook`",
        "Where to `POST` the JSON. `https://`, or `http://` for a loopback address.",
    ),
    (
        "secret",
        Kind::Str(StrRule::Any),
        "`webhook`",
        "Signs the body with HMAC-SHA256 in the `X-Botd-Signature` header: an absolute path or one under `~/` to a file that holds the secret, or the name of an environment variable of the server. Never the secret itself.",
    ),
];

/// Whether `url` is `https://`, or `http://` to a loopback host, with no
/// user and no fragment.
fn webhook_url(url: &str) -> Result<(), String> {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (
            false,
            url.strip_prefix("http://")
                .ok_or("is not an `https://` URL")?,
        ),
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    if authority.is_empty() || authority.contains('@') || rest.contains('#') {
        return Err("is not an `https://` URL with a host, no user and no fragment".to_owned());
    }
    if secure {
        return Ok(());
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or("", |(host, _)| host),
        None => authority.split(':').next().unwrap_or_default(),
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if loopback {
        Ok(())
    } else {
        Err("is a plain `http://` URL, which is only for a loopback address".to_owned())
    }
}

fn secret_source(s: &str) -> Result<SecretSource, String> {
    if StrRule::CredentialPath.check(s).is_ok() {
        CredentialPath::parse_str(s).map(SecretSource::File)
    } else {
        EnvName::parse_str(s).map(SecretSource::Env).map_err(|_| {
            "is not an absolute path, a path under `~/`, or an environment variable name".to_owned()
        })
    }
}

impl Notifiers {
    pub(super) fn parse_all(value: &Value) -> Result<Vec<Notifier>, String> {
        let array = value
            .as_array()
            .ok_or_else(|| expected("an array of notifier tables"))?;
        array
            .iter()
            .enumerate()
            .map(|(i, v)| parse_one(v).map_err(|e| format!("notifier {}: {e}", i + 1)))
            .collect()
    }
}

fn parse_one(value: &Value) -> Result<Notifier, String> {
    let table = value
        .as_inline_table()
        .ok_or_else(|| expected("a notifier table"))?;
    let kind = table.get("kind").ok_or("`kind` is required")?;
    let (_, kind_kind, ..) = NOTIFIER_KEYS[0];
    kind_kind.check(kind).map_err(|e| format!("`kind`: {e}"))?;
    let kind = kind.as_str().unwrap_or_default();
    for (key, v) in table {
        let Some((_, k, used_by, _)) = NOTIFIER_KEYS.iter().find(|(name, ..)| *name == key) else {
            return Err(format!("unknown notifier key `{key}`"));
        };
        if *used_by != "all" && *used_by != format!("`{kind}`") {
            return Err(format!("`{key}` does not apply to a `{kind}` notifier"));
        }
        // A rejected `secret` is never quoted, and neither is a rejected `url`,
        // which may carry a token.
        k.check(v).map_err(|e| {
            if matches!(key, "url" | "secret") {
                format!("`{key}` is not valid")
            } else {
                format!("`{key}`: {e}")
            }
        })?;
    }
    let events = table
        .get("events")
        .map(Vec::<NotificationEvent>::parse)
        .transpose()?;
    let kind = match kind {
        "system" => NotifierKind::System,
        "command" => {
            let command = table
                .get("command")
                .ok_or("`command` is required for a `command` notifier")?;
            let command: Vec<String> = Vec::parse(command)?;
            if command.first().is_none_or(String::is_empty) {
                return Err("`command` must name a program".into());
            }
            NotifierKind::Command { command }
        }
        _ => {
            let url = table
                .get("url")
                .and_then(Value::as_str)
                .ok_or("`url` is required for a `webhook` notifier")?;
            webhook_url(url).map_err(|e| format!("`url` {e}"))?;
            let secret = table
                .get("secret")
                .and_then(Value::as_str)
                .map(secret_source)
                .transpose()
                .map_err(|e| format!("`secret` {e}"))?;
            NotifierKind::Webhook {
                url: url.to_owned(),
                secret,
            }
        }
    };
    Ok(Notifier { events, kind })
}

impl ConfigValue for Notifiers {
    const KIND: Kind = Kind::Notifiers;
    fn parse(value: &Value) -> Result<Self, String> {
        Self::parse_all(value).map(Self)
    }
}
