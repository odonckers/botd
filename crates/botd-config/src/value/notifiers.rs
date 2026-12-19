//! The `[notify] notifiers` array: where the server sends what waits on
//! you when no front end is in use.

use botd_domain::{EventFilter, NotifiedEvent, is_loopback_host};
use toml_edit::Value;

use super::tables::{Entry, KindedTable, TableKey, UsedBy};
use super::{ConfigValue, CredentialPath, EnvName, Kind, Scalar, StrRule};

/// Where a webhook's signing secret comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretSource {
    /// A file that holds the secret.
    File(CredentialPath),
    /// The server's own environment variable of this name.
    Env(EnvName),
}

/// Where a webhook posts: `https://`, or `http://` to a loopback host, with
/// no user and no fragment. The URL may carry a token, so it is never shown.
#[derive(Clone, PartialEq, Eq)]
pub struct WebhookUrl {
    text: String,
    loopback: bool,
}

impl WebhookUrl {
    pub fn parse_str(url: &str) -> Result<Self, String> {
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
        let host = match authority.strip_prefix('[') {
            Some(v6) => v6.split_once(']').map_or("", |(host, _)| host),
            None => authority.split(':').next().unwrap_or_default(),
        };
        let loopback = is_loopback_host(host);
        if !secure && !loopback {
            return Err(
                "is a plain `http://` URL, which is only for a loopback address".to_owned(),
            );
        }
        Ok(Self {
            text: url.to_owned(),
            loopback,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the host is this machine, so no proxy is needed to reach it.
    pub const fn is_loopback(&self) -> bool {
        self.loopback
    }
}

impl std::fmt::Debug for WebhookUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookUrl(..)")
    }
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
        url: WebhookUrl,
        secret: Option<SecretSource>,
    },
}

impl NotifierKind {
    /// The kind as the configuration and the log write it.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Command { .. } => "command",
            Self::Webhook { .. } => "webhook",
        }
    }
}

/// One entry of `[notify] notifiers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notifier {
    /// The events it takes. Absent in the file means every event `[notify]
    /// events` names.
    pub events: EventFilter,
    pub kind: NotifierKind,
}

/// The notifiers, tried in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notifiers(pub Vec<Notifier>);

/// The keys of one notifier table.
pub const NOTIFIERS: KindedTable = KindedTable::new(
    "notifier",
    &[
        TableKey::new(
            "kind",
            Kind::Str(StrRule::OneOf(&["system", "command", "webhook"])),
            UsedBy::All,
            "`system`, `command` or `webhook`.",
        ),
        TableKey::new(
            "events",
            Kind::List(StrRule::OneOf(NotifiedEvent::NAMES)),
            UsedBy::All,
            "The events this notifier takes, from the `events` of `[notify]`. Absent means all of them.",
        ),
        TableKey::new(
            "command",
            Kind::List(StrRule::Any),
            UsedBy::Kind("command"),
            "The program and its arguments, run with no shell, in the server's environment and in your home folder. The notification is JSON on its standard input, and it must exit 0 within 10 seconds. A first item that starts with `~/` is under your home folder.",
        ),
        TableKey::new(
            "url",
            Kind::Str(StrRule::HttpUrl),
            UsedBy::Kind("webhook"),
            "Where to `POST` the JSON. `https://`, or `http://` for a loopback address.",
        )
        .private(),
        TableKey::new(
            "secret",
            Kind::Str(StrRule::Any),
            UsedBy::Kind("webhook"),
            "Signs the body with HMAC-SHA256 in the `X-Botd-Signature` header: an absolute path or one under `~/` to a file that holds the secret, or the name of an environment variable of the server. Never the secret itself.",
        )
        .private(),
    ],
    // A webhook's URL may carry a token.
    true,
    r#"[{ kind = "command", command = ["notify-me"] }]"#,
    |value| Notifiers::parse_all(value).map(drop),
);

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
        NOTIFIERS.parse(value, Notifier::parse)
    }
}

impl Notifier {
    fn parse(entry: &Entry<'_>) -> Result<Self, String> {
        let events = match entry.get("events") {
            Some(events) => {
                EventFilter::Only(Vec::<NotifiedEvent>::parse(events)?.into_iter().collect())
            }
            None => EventFilter::All,
        };
        let kind = match entry.kind {
            "system" => NotifierKind::System,
            "command" => {
                let command: Vec<String> = Vec::parse(entry.need("command")?)?;
                if command.first().is_none_or(String::is_empty) {
                    return Err("`command` must name a program".into());
                }
                NotifierKind::Command { command }
            }
            _ => {
                let url = entry.need("url")?.as_str().unwrap_or_default();
                let url = WebhookUrl::parse_str(url).map_err(|e| format!("`url` {e}"))?;
                let secret = entry
                    .str("secret")
                    .map(secret_source)
                    .transpose()
                    .map_err(|e| format!("`secret` {e}"))?;
                NotifierKind::Webhook { url, secret }
            }
        };
        Ok(Self { events, kind })
    }
}

impl ConfigValue for Notifiers {
    const KIND: Kind = Kind::Table(&NOTIFIERS);
    fn parse(value: &Value) -> Result<Self, String> {
        Self::parse_all(value).map(Self)
    }
}
