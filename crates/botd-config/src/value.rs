//! Value types. Each Rust type a key can hold names its [`Kind`], which drives
//! validation, the JSON Schema, the docs and parsing from command-line text.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration as StdDuration;

use toml_edit::Value;

/// The shape of a value, as the schema describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bool,
    Integer {
        min: i64,
        max: i64,
    },
    Str(StrRule),
    /// An array of strings.
    List(StrRule),
    /// A table whose values are strings.
    Map(StrRule),
    /// A table of model options: strings, booleans or numbers by option id.
    Options,
    /// An array of route tables. See [`ROUTE_KEYS`].
    Routes,
    /// An array of notifier tables. See [`NOTIFIER_KEYS`].
    Notifiers,
    /// A key binding: one key sequence or an array of them.
    Binding,
}

/// What a string must look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrRule {
    Any,
    OneOf(&'static [&'static str]),
    /// A whole number and a unit, `30s`, `5m`, `2h` or `14d`, from `min` to
    /// `max` seconds.
    Duration {
        min: u64,
        max: u64,
    },
    /// A duration as above, or `""` for none.
    DurationOrEmpty {
        min: u64,
        max: u64,
    },
    /// A whole number and a unit, `512B`, `64KiB`, `8MiB` or `1GiB`, from
    /// `min` to `max` bytes.
    Size {
        min: u64,
        max: u64,
    },
    /// `host:port`.
    HostPort,
    /// `profile/model`, or `""` for none.
    ModelRef,
    /// An environment variable name.
    EnvName,
    /// An absolute path or one under `~/`, naming a file that holds a credential.
    CredentialPath,
    /// An absolute path or one under `~/`, or `""` for none.
    PathOrEmpty,
    /// An `http://` or `https://` URL with a host.
    HttpUrl,
    /// `botmemd`, `off`, an absolute path or a path under `~/` to a Unix
    /// socket, or an `http://` or `https://` URL.
    MemoryServer,
    /// `managed`, or a `postgres://` or `postgresql://` URL that names a user
    /// and holds no password. See `database_url`.
    DatabaseUrl,
    /// A name (lowercase letters, digits and `-`), or `""` for none.
    NameOrEmpty,
    /// A name: lowercase letters, digits and `-`.
    Name,
    /// A UUID in lowercase hexadecimal, `8-4-4-4-12`.
    Uuid,
    /// Any string, and a secret: shown only as [`REDACTED`]. See [`SecretString`].
    Secret,
}

impl Kind {
    /// The type as the docs name it.
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Integer { .. } => "integer",
            Self::Str(StrRule::Duration { .. } | StrRule::DurationOrEmpty { .. }) => "duration",
            Self::Str(StrRule::Size { .. }) => "size",
            Self::Str(_) => "string",
            Self::List(_) => "array of strings",
            Self::Map(StrRule::Secret) => "table of secret strings",
            Self::Map(_) => "table of strings",
            Self::Options => "table",
            Self::Routes | Self::Notifiers => "array of tables",
            Self::Binding => "string or array of strings",
        }
    }

    /// Whether a value of this kind is a secret, shown only as [`REDACTED`].
    pub fn holds_secrets(self) -> bool {
        matches!(
            self,
            Self::Str(StrRule::Secret) | Self::List(StrRule::Secret) | Self::Map(StrRule::Secret)
        )
    }

    /// Whether an error about a value of this kind leaves the value out. True
    /// for secrets, and for the paths and names that stand in for secrets,
    /// where a rejected value is most likely a secret typed in the wrong place.
    pub fn hides_rejected_values(self) -> bool {
        match self {
            Self::Str(rule) | Self::List(rule) | Self::Map(rule) => rule.hides_rejected_values(),
            _ => false,
        }
    }

    /// Checks that `value` has this kind.
    pub(crate) fn check(self, value: &Value) -> Result<(), String> {
        match self {
            Self::Bool => value
                .as_bool()
                .map(drop)
                .ok_or_else(|| expected("a boolean")),
            Self::Integer { min, max } => match value.as_integer() {
                Some(n) if (min..=max).contains(&n) => Ok(()),
                Some(n) => Err(format!("{n} is outside {min}..={max}")),
                None => Err(expected("an integer")),
            },
            Self::Str(rule) => rule.check(str_of(value)?),
            Self::List(rule) => {
                let array = value
                    .as_array()
                    .ok_or_else(|| expected("an array of strings"))?;
                array.iter().try_for_each(|item| rule.check(str_of(item)?))
            }
            Self::Map(rule) => {
                let table = value.as_inline_table().ok_or_else(|| expected("a table"))?;
                table.iter().try_for_each(|(k, v)| {
                    let s = v
                        .as_str()
                        .ok_or_else(|| format!("`{k}` must be a string"))?;
                    rule.check(s).map_err(|e| format!("`{k}`: {e}"))
                })
            }
            Self::Options => {
                let table = value.as_inline_table().ok_or_else(|| expected("a table"))?;
                table.iter().try_for_each(|(k, v)| match v {
                    Value::String(_) | Value::Integer(_) | Value::Float(_) | Value::Boolean(_) => {
                        Ok(())
                    }
                    _ => Err(format!("`{k}` must be a string, number or boolean")),
                })
            }
            Self::Routes => Route::parse_all(value).map(drop),
            Self::Notifiers => Notifiers::parse_all(value).map(drop),
            Self::Binding => match value {
                Value::String(_) => Ok(()),
                Value::Array(a) => a.iter().try_for_each(|v| str_of(v).map(drop)),
                _ => Err(expected("a string or an array of strings")),
            },
        }
    }

    /// Parses command-line or environment text as a value of this kind.
    ///
    /// Strings are taken as typed unless they are quoted TOML strings. Arrays
    /// are comma-separated items, or a TOML array when the text starts with
    /// `[`. Tables are TOML inline tables.
    pub(crate) fn parse_text(self, text: &str) -> Result<Value, String> {
        let hide = self.hides_rejected_values();
        let toml = |t: &str| {
            t.parse::<Value>().map_err(|e| {
                if hide {
                    format!("is not a TOML value: {}", e.message().trim())
                } else {
                    format!("`{t}` is not a TOML value: {}", e.to_string().trim())
                }
            })
        };
        let quoted = text.starts_with('"') || text.starts_with('\'');
        let value = match self {
            Self::Str(_) if !quoted => Value::from(text),
            Self::List(_) if text.starts_with('[') => toml(text).map_err(|e| {
                format!(
                    "{e}. Text that starts with `[` is read as a TOML array, such as `[\"a\", \"b\"]`; \
                     quote an item that starts with `[`, such as `[\"[x] y\"]`"
                )
            })?,
            Self::List(_) => {
                let items = text.split(',').map(str::trim).filter(|s| !s.is_empty());
                Value::Array(items.collect())
            }
            Self::Binding if !quoted && !text.starts_with('[') => Value::from(text),
            Self::Binding if !quoted => toml(text).map_err(|e| {
                format!(
                    "{e}. Text that starts with `[` is read as a TOML array, such as `[\"g g\", \"ctrl+k\"]`; \
                     to bind a key that starts with `[`, quote it, such as `'\"[\"'`"
                )
            })?,
            _ => toml(text)?,
        };
        self.check(&value)?;
        Ok(value)
    }
}

impl StrRule {
    fn hides_rejected_values(self) -> bool {
        matches!(
            self,
            Self::Secret | Self::CredentialPath | Self::EnvName | Self::DatabaseUrl
        )
    }

    fn check(self, s: &str) -> Result<(), String> {
        let ok = match self {
            Self::Any | Self::Secret => true,
            Self::OneOf(allowed) => {
                return if allowed.contains(&s) {
                    Ok(())
                } else {
                    Err(format!("`{s}` is not one of {}", list(allowed)))
                };
            }
            Self::Duration { min, max } => return parse_duration(s, min, max).map(drop),
            Self::DurationOrEmpty { min, max } => {
                return if s.is_empty() {
                    Ok(())
                } else {
                    parse_duration(s, min, max).map(drop)
                };
            }
            Self::Size { min, max } => return parse_size(s, min, max).map(drop),
            Self::HostPort => s
                .rsplit_once(':')
                .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok()),
            Self::ModelRef => {
                s.is_empty()
                    || s.split_once('/')
                        .is_some_and(|(i, m)| !i.is_empty() && !m.is_empty())
            }
            Self::EnvName => {
                !s.is_empty()
                    && !s.starts_with(|c: char| c.is_ascii_digit())
                    && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            }
            Self::CredentialPath => s.starts_with('/') || s.starts_with("~/"),
            Self::PathOrEmpty => s.is_empty() || Self::CredentialPath.check(s).is_ok(),
            Self::MemoryServer => {
                matches!(s, "botmemd" | "off")
                    || Self::CredentialPath.check(s).is_ok()
                    || ["http://", "https://"]
                        .iter()
                        .any(|scheme| s.strip_prefix(scheme).is_some_and(|rest| !rest.is_empty()))
            }
            Self::DatabaseUrl => {
                return if s == "managed" {
                    Ok(())
                } else {
                    // The reasons never quote the value, which may hold a password.
                    crate::database_url::check(s)
                        .map_err(|reason| format!("is not {}: {reason}", self.describe()))
                };
            }
            Self::HttpUrl => ["http://", "https://"]
                .iter()
                .any(|scheme| s.strip_prefix(scheme).is_some_and(|rest| !rest.is_empty())),
            Self::NameOrEmpty => s.is_empty() || Name::new(s).is_ok(),
            Self::Name => Name::new(s).is_ok(),
            Self::Uuid => is_uuid(s),
        };
        if ok {
            Ok(())
        } else if self.hides_rejected_values() {
            Err(format!("is not {}", self.describe()))
        } else {
            Err(format!("`{s}` is not {}", self.describe()))
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Any | Self::Secret => "a string",
            Self::OneOf(_) => "an allowed value",
            Self::Duration { .. } => "a duration such as `30s`, `5m`, `2h` or `14d`",
            Self::DurationOrEmpty { .. } => "a duration such as `5m`, or empty",
            Self::Size { .. } => "a size such as `512B`, `64KiB`, `8MiB` or `1GiB`",
            Self::HostPort => "`host:port`",
            Self::ModelRef => "`profile/model` or empty",
            Self::EnvName => "an environment variable name",
            Self::CredentialPath => "an absolute path or a path under `~/`",
            Self::PathOrEmpty => "an absolute path, a path under `~/`, or empty",
            Self::HttpUrl => "an `http://` or `https://` URL",
            Self::MemoryServer => {
                "`botmemd`, `off`, a socket path, or an `http://` or `https://` URL"
            }
            Self::DatabaseUrl => {
                "`managed`, or a `postgres://user@host/database` URL with no password"
            }
            Self::NameOrEmpty => "a name of lowercase letters, digits and `-`, or empty",
            Self::Name => "a name of lowercase letters, digits and `-`",
            Self::Uuid => {
                "a UUID in lowercase hexadecimal, such as `0198f2a4-7c3e-7d10-8a52-3b6f9e41c0d7`"
            }
        }
    }
}

/// Whether `s` is `8-4-4-4-12` lowercase hexadecimal digits.
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

fn expected(what: &str) -> String {
    format!("expected {what}")
}

fn str_of(value: &Value) -> Result<&str, String> {
    value.as_str().ok_or_else(|| expected("a string"))
}

fn list(items: &[&str]) -> String {
    let quoted: Vec<String> = items.iter().map(|s| format!("`{s}`")).collect();
    quoted.join(", ")
}

pub const MINUTE: u64 = 60;
pub const HOUR: u64 = 60 * MINUTE;
pub const DAY: u64 = 24 * HOUR;

const UNITS: [(&str, u64); 4] = [("d", DAY), ("h", HOUR), ("m", MINUTE), ("s", 1)];

/// Parses a duration of `min` to `max` seconds. A number too large for any
/// unit is outside the bounds, never a wrapped value.
fn parse_duration(s: &str, min: u64, max: u64) -> Result<StdDuration, String> {
    let shape = || format!("`{s}` is not a duration such as `30s`, `5m`, `2h` or `14d`");
    let unit_at = s.find(|c: char| !c.is_ascii_digit()).ok_or_else(shape)?;
    let (_, unit) = UNITS
        .iter()
        .find(|(name, _)| *name == &s[unit_at..])
        .filter(|_| unit_at > 0)
        .ok_or_else(shape)?;
    let secs = s[..unit_at]
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(*unit));
    match secs {
        Some(secs) if (min..=max).contains(&secs) => Ok(StdDuration::from_secs(secs)),
        _ => Err(format!(
            "`{s}` is outside `{}` to `{}`",
            format_duration(min),
            format_duration(max)
        )),
    }
}

pub const KIB: u64 = 1024;
pub const MIB: u64 = 1024 * KIB;
pub const GIB: u64 = 1024 * MIB;

const SIZE_UNITS: [(&str, u64); 4] = [("GiB", GIB), ("MiB", MIB), ("KiB", KIB), ("B", 1)];

/// Parses a size of `min` to `max` bytes. A number too large for any unit is
/// outside the bounds, never a wrapped value.
fn parse_size(s: &str, min: u64, max: u64) -> Result<u64, String> {
    let shape = || format!("`{s}` is not a size such as `512B`, `64KiB`, `8MiB` or `1GiB`");
    let unit_at = s.find(|c: char| !c.is_ascii_digit()).ok_or_else(shape)?;
    let (_, unit) = SIZE_UNITS
        .iter()
        .find(|(name, _)| *name == &s[unit_at..])
        .filter(|_| unit_at > 0)
        .ok_or_else(shape)?;
    let bytes = s[..unit_at]
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(*unit));
    match bytes {
        Some(bytes) if (min..=max).contains(&bytes) => Ok(bytes),
        _ => Err(format!(
            "`{s}` is outside `{}` to `{}`",
            format_size(min),
            format_size(max)
        )),
    }
}

/// Bytes written in the largest unit that divides them, such as `64KiB`.
pub(crate) fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0B".to_owned();
    }
    let (name, unit) = SIZE_UNITS
        .iter()
        .find(|(_, unit)| bytes.is_multiple_of(*unit))
        .unwrap_or(&("B", 1));
    format!("{}{name}", bytes / unit)
}

/// Seconds written in the largest unit that divides them, such as `7d`.
pub(crate) fn format_duration(secs: u64) -> String {
    let (name, unit) = UNITS
        .iter()
        .find(|(_, unit)| secs.is_multiple_of(*unit))
        .unwrap_or(&("s", 1));
    format!("{}{name}", secs / unit)
}

/// A Rust type a key can hold.
pub trait ConfigValue: Sized {
    const KIND: Kind;
    /// Parses a value. Never fails on a value that `KIND` accepts.
    fn parse(value: &Value) -> Result<Self, String>;
}

/// A type written as one string.
pub trait Scalar: Sized {
    const RULE: StrRule;
    /// Parses a string, failing on any string `RULE` rejects. The only way to
    /// build the type from text, so no value of it skips validation.
    fn parse_str(s: &str) -> Result<Self, String>;
}

impl<T: Scalar> ConfigValue for T {
    const KIND: Kind = Kind::Str(T::RULE);
    fn parse(value: &Value) -> Result<Self, String> {
        T::parse_str(str_of(value)?)
    }
}

impl<T: Scalar> ConfigValue for Vec<T> {
    const KIND: Kind = Kind::List(T::RULE);
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        let array = value.as_array().ok_or_else(|| expected("an array"))?;
        array.iter().map(T::parse).collect()
    }
}

impl<T: Scalar> ConfigValue for BTreeMap<String, T> {
    const KIND: Kind = Kind::Map(T::RULE);
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        let table = value.as_inline_table().ok_or_else(|| expected("a table"))?;
        table
            .iter()
            .map(|(k, v)| Ok((k.to_owned(), T::parse(v)?)))
            .collect()
    }
}

impl ConfigValue for bool {
    const KIND: Kind = Kind::Bool;
    fn parse(value: &Value) -> Result<Self, String> {
        value.as_bool().ok_or_else(|| expected("a boolean"))
    }
}

impl ConfigValue for u16 {
    const KIND: Kind = Kind::Integer {
        min: 1,
        max: u16::MAX as i64,
    };
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        let n = value.as_integer().ok_or_else(|| expected("an integer"))?;
        Self::try_from(n).map_err(|e| e.to_string())
    }
}

mod access;
mod bounded;
mod notifiers;
pub use access::{ConfigureTarget, Group, ReportsTo, Target};
pub use bounded::{MaxHops, MaxSessions, Percent};
pub use notifiers::{NOTIFIER_KEYS, Notifier, NotifierKind, Notifiers, SecretSource};

/// Where the memory server is. See `memory.server`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryServer {
    /// botmemd's socket in this machine's runtime directory.
    Botmemd,
    /// No memory.
    Off,
    /// A Unix socket, as written: absolute or under `~/`.
    Socket(CredentialPath),
    /// An `http://` or `https://` URL.
    Url(String),
}

impl Scalar for MemoryServer {
    const RULE: StrRule = StrRule::MemoryServer;
    fn parse_str(s: &str) -> Result<Self, String> {
        Self::RULE.check(s)?;
        Ok(match s {
            "botmemd" => Self::Botmemd,
            "off" => Self::Off,
            _ if s.starts_with("http://") || s.starts_with("https://") => Self::Url(s.to_owned()),
            _ => Self::Socket(CredentialPath::parse_str(s)?),
        })
    }
}

/// Where the store's PostgreSQL database is. See `store.database`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreDatabase {
    /// The cluster botd runs itself, on a Unix socket only.
    Managed,
    /// The user's own server, as a `postgres://` or `postgresql://` URL
    /// that names a user and holds no password.
    Url(String),
}

impl Scalar for StoreDatabase {
    const RULE: StrRule = StrRule::DatabaseUrl;
    fn parse_str(s: &str) -> Result<Self, String> {
        Self::RULE.check(s)?;
        Ok(if s == "managed" {
            Self::Managed
        } else {
            Self::Url(s.to_owned())
        })
    }
}

impl Scalar for String {
    const RULE: StrRule = StrRule::Any;
    fn parse_str(s: &str) -> Result<Self, String> {
        Ok(s.to_owned())
    }
}

/// A span of time from `MIN` to `MAX` seconds, written as a whole number and
/// a unit: `30s`, `5m`, `2h`, `14d`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Duration<const MIN: u64, const MAX: u64>(StdDuration);

impl<const MIN: u64, const MAX: u64> Duration<MIN, MAX> {
    pub fn get(self) -> StdDuration {
        self.0
    }
}

impl<const MIN: u64, const MAX: u64> Scalar for Duration<MIN, MAX> {
    const RULE: StrRule = StrRule::Duration { min: MIN, max: MAX };
    fn parse_str(s: &str) -> Result<Self, String> {
        parse_duration(s, MIN, MAX).map(Self)
    }
}

/// A number of bytes from `MIN` to `MAX`, written as a whole number and a
/// unit: `512B`, `64KiB`, `8MiB`, `1GiB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size<const MIN: u64, const MAX: u64>(u64);

impl<const MIN: u64, const MAX: u64> Size<MIN, MAX> {
    pub fn bytes(self) -> u64 {
        self.0
    }
}

impl<const MIN: u64, const MAX: u64> Scalar for Size<MIN, MAX> {
    const RULE: StrRule = StrRule::Size { min: MIN, max: MAX };
    fn parse_str(s: &str) -> Result<Self, String> {
        parse_size(s, MIN, MAX).map(Self)
    }
}

/// A duration as [`Duration`], or `""` meaning never or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaybeDuration<const MIN: u64, const MAX: u64>(Option<StdDuration>);

impl<const MIN: u64, const MAX: u64> MaybeDuration<MIN, MAX> {
    /// The duration, or `None` for never or off.
    pub fn get(self) -> Option<StdDuration> {
        self.0
    }
}

impl<const MIN: u64, const MAX: u64> Scalar for MaybeDuration<MIN, MAX> {
    const RULE: StrRule = StrRule::DurationOrEmpty { min: MIN, max: MAX };
    fn parse_str(s: &str) -> Result<Self, String> {
        if s.is_empty() {
            return Ok(Self(None));
        }
        parse_duration(s, MIN, MAX).map(|d| Self(Some(d)))
    }
}

/// A preset name: lowercase ASCII letters, digits and `-`. Names bots,
/// presets, workflows and project scripts, and is safe to use as a file name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(String);

impl Name {
    pub fn new(s: &str) -> Result<Self, String> {
        let ok = !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if ok {
            Ok(Self(s.to_owned()))
        } else {
            Err(format!(
                "`{s}` is not a name of lowercase letters, digits and `-`"
            ))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Scalar for Name {
    const RULE: StrRule = StrRule::Name;
    fn parse_str(s: &str) -> Result<Self, String> {
        Self::new(s)
    }
}

macro_rules! string_newtype {
    ($($(#[$meta:meta])* $name:ident => $rule:expr;)*) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Scalar for $name {
            const RULE: StrRule = $rule;
            fn parse_str(s: &str) -> Result<Self, String> {
                Self::RULE.check(s)?;
                Ok(Self(s.to_owned()))
            }
        }
    )*};
}

impl CredentialPath {
    /// The file the path names, with a leading `~/` taken from `home`.
    /// `None` when the path starts with `~/` and there is no `home`.
    pub fn resolve(&self, home: Option<&Path>) -> Option<PathBuf> {
        match self.0.strip_prefix("~/") {
            Some(rest) => home.map(|home| home.join(rest)),
            None => Some(PathBuf::from(&self.0)),
        }
    }
}

/// A path as [`CredentialPath`] has it, or `""` for none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaybePath(Option<CredentialPath>);

impl MaybePath {
    /// The path, or `None` when empty.
    pub fn get(&self) -> Option<&CredentialPath> {
        self.0.as_ref()
    }
}

impl Scalar for MaybePath {
    const RULE: StrRule = StrRule::PathOrEmpty;
    fn parse_str(s: &str) -> Result<Self, String> {
        Self::RULE.check(s)?;
        Ok(Self((!s.is_empty()).then(|| CredentialPath(s.to_owned()))))
    }
}

string_newtype! {
    /// `host:port`.
    HostPort => StrRule::HostPort;
    /// An environment variable name.
    EnvName => StrRule::EnvName;
    /// A path to a file that holds a credential. Never the credential itself.
    CredentialPath => StrRule::CredentialPath;
    /// An `http://` or `https://` URL.
    HttpUrl => StrRule::HttpUrl;
    /// The name of a bot, or empty.
    NameRef => StrRule::NameOrEmpty;
    /// A UUID, such as a bot's id.
    Uuid => StrRule::Uuid;
}

/// How a secret prints.
pub const REDACTED: &str = "<redacted>";

/// A value the schema marks secret, such as the value of a variable in
/// `profiles.<profile>.env`. `Debug` and `Display` print [`REDACTED`]; only
/// [`expose_secret`](Self::expose_secret) returns the text.
///
/// ```
/// use botd_config::value::{Scalar, SecretString};
/// let key = SecretString::parse_str("sk-123").unwrap();
/// assert_eq!(format!("{key} {key:?}"), "<redacted> <redacted>");
/// assert_eq!(key.expose_secret(), "sk-123");
/// ```
///
/// The text cannot be reached any other way:
///
/// ```compile_fail,E0616
/// use botd_config::value::{Scalar, SecretString};
/// let key = SecretString::parse_str("sk-123").unwrap();
/// let text: &str = &key.0;
/// ```
///
/// ```compile_fail,E0308
/// use botd_config::value::{Scalar, SecretString};
/// let key = SecretString::parse_str("sk-123").unwrap();
/// let text: &str = &key;
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    /// The secret itself. Only the harness adapter, which sets a child
    /// process's environment, reads it.
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl Scalar for SecretString {
    const RULE: StrRule = StrRule::Secret;
    fn parse_str(s: &str) -> Result<Self, String> {
        Ok(Self(s.to_owned()))
    }
}

/// `profile/model`, or empty for none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef(String);

impl ModelRef {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The profile and the model id, or `None` when empty.
    pub fn parts(&self) -> Option<(&str, &str)> {
        self.0.split_once('/')
    }
}

impl Scalar for ModelRef {
    const RULE: StrRule = StrRule::ModelRef;
    fn parse_str(s: &str) -> Result<Self, String> {
        Self::RULE.check(s)?;
        Ok(Self(s.to_owned()))
    }
}

/// Declares an enum written as one of a fixed set of strings.
macro_rules! choice {
    ($($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? })*) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [&'static str] = &[$($text),+];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl Scalar for $name {
            const RULE: StrRule = StrRule::OneOf(Self::ALL);
            fn parse_str(s: &str) -> Result<Self, String> {
                match s {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(format!("`{s}` is not one of {}", list(Self::ALL))),
                }
            }
        }
    )*};
}

choice! {
    DeviceRole { Operator = "operator", Observer = "observer" }
    LogLevel { Error = "error", Warn = "warn", Info = "info", Debug = "debug", Trace = "trace" }
    Durability { Full = "full", Normal = "normal" }
    PermissionMode {
        ApprovalRequired = "approval_required",
        AutoAcceptEdits = "auto_accept_edits",
        Auto = "auto",
        FullAccess = "full_access",
    }
    RunIn { Project = "project", Worktree = "worktree" }
    FollowUp { Steer = "steer", Queue = "queue" }
    IdleCompaction { OnReturn = "on_return", BeforeCacheExpires = "before_cache_expires", Off = "off" }
    Submodules { Recursive = "recursive", TopLevel = "top_level", None = "none" }
    BranchNaming { Static = "static", Generated = "generated" }
    CommitStyle {
        RepoConventions = "repo_conventions",
        ConventionalCommits = "conventional_commits",
        Custom = "custom",
    }
    /// The agent program a profile runs: a vendor's harness, or botd's own.
    HarnessKind { Claude = "claude", Codex = "codex", Pi = "pi", Acp = "acp", Botd = "botd" }
    /// The wire format a provider's API speaks.
    Api { Mistral = "mistral", Openai = "openai" }
    Rex { Auto = "auto", Off = "off" }
    Border { Rounded = "rounded", Plain = "plain", Thick = "thick", Double = "double", None = "none" }
    Panes { Relaxed = "relaxed", Boxed = "boxed", Compact = "compact" }
    Layout { Wide = "wide", Narrow = "narrow", Auto = "auto" }
    ToolCalls { ShowAll = "show_all", HideSuccessful = "hide_successful", HideAll = "hide_all" }
    DiffLayout { Unified = "unified", Split = "split" }
    TimeFormat { H24 = "24h", H12 = "12h" }
    ThreadSort { Updated = "updated", Created = "created" }
    NotificationEvent {
        Decision = "decision",
        TaskFinished = "task_finished",
        TaskFailed = "task_failed",
        TurnFinished = "turn_finished",
        TurnFailed = "turn_failed",
    }
    MissedFire { RunOnce = "run_once", Skip = "skip" }
    ToolClass { Web = "web", Read = "read", Edit = "edit", Shell = "shell" }
    AskMode { Once = "once", Continue = "continue", Tui = "tui" }
    AskIn { Scratch = "scratch", Here = "here" }
    // The three below run from the narrowest to the widest, so `>` says one is wider than another.
    Oversee { None = "none", Reports = "reports", Team = "team" }
    CreateBots { No = "no", Ask = "ask", Yes = "yes" }
    Sessions { None = "none", Start = "start", Manage = "manage" }
    AskStep {
        MessageBot = "message_bot",
        HandOffTask = "hand_off_task",
        StartWorker = "start_worker",
        StartSession = "start_session",
        CreateBot = "create_bot",
        Configure = "configure",
    }
    // From the narrowest to the widest, like the two above: a soul that is
    // `ask` waits for you, so `tell`, which writes at once, gives a bot more.
    SoulPolicy { Locked = "locked", Ask = "ask", Tell = "tell" }
}

/// One model option's value.
#[derive(Debug, Clone, PartialEq)]
pub enum OptionValue {
    Str(String),
    Bool(bool),
    Int(i64),
    Float(f64),
}

/// Model options by option id, such as `effort = "high"`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelOptions(pub BTreeMap<String, OptionValue>);

impl ConfigValue for ModelOptions {
    const KIND: Kind = Kind::Options;
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        let table = value.as_inline_table().ok_or_else(|| expected("a table"))?;
        let options = table.iter().filter_map(|(k, v)| {
            let option = match v {
                Value::String(s) => OptionValue::Str(s.value().clone()),
                Value::Boolean(b) => OptionValue::Bool(*b.value()),
                Value::Integer(n) => OptionValue::Int(*n.value()),
                Value::Float(x) => OptionValue::Float(*x.value()),
                _ => return None,
            };
            Some((k.to_owned(), option))
        });
        Ok(Self(options.collect()))
    }
}

/// The keys bound to one action. Empty unbinds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBinding(pub Vec<String>);

impl ConfigValue for KeyBinding {
    const KIND: Kind = Kind::Binding;
    fn parse(value: &Value) -> Result<Self, String> {
        Self::KIND.check(value)?;
        Ok(Self(match value {
            Value::Array(a) => a
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            v => v.as_str().map(str::to_owned).into_iter().collect(),
        }))
    }
}

/// One way to reach a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// A local socket. `None` means this machine's default socket.
    Socket { path: Option<String> },
    /// A command whose standard input and output become the connection.
    Bridge { command: Vec<String> },
    /// A server's TCP listener.
    Tcp { address: HostPort },
}

/// The keys of one route table: name, type, the kinds that use it, meaning.
pub const ROUTE_KEYS: &[(&str, Kind, &str, &str)] = &[
    (
        "kind",
        Kind::Str(StrRule::OneOf(&["socket", "bridge", "tcp"])),
        "all",
        "`socket`, `bridge` or `tcp`.",
    ),
    (
        "path",
        Kind::Str(StrRule::Any),
        "`socket`",
        "Socket path. Empty means this machine's default socket.",
    ),
    (
        "command",
        Kind::List(StrRule::Any),
        "`bridge`",
        "A command whose standard input and output become the connection. `bot host add --ssh <host>` writes `[\"ssh\", \"<host>\", \"bot\", \"bridge\"]`.",
    ),
    (
        "address",
        Kind::Str(StrRule::HostPort),
        "`tcp`",
        "`host:port` of a server's TCP listener. Needs pairing first, which milestone 7 brings; until then `bot` passes over a `tcp` route.",
    ),
];

impl Route {
    fn parse_all(value: &Value) -> Result<Vec<Self>, String> {
        let array = value
            .as_array()
            .ok_or_else(|| expected("an array of route tables"))?;
        array
            .iter()
            .enumerate()
            .map(|(i, v)| Self::parse_one(v).map_err(|e| format!("route {}: {e}", i + 1)))
            .collect()
    }

    fn parse_one(value: &Value) -> Result<Self, String> {
        let table = value
            .as_inline_table()
            .ok_or_else(|| expected("a route table"))?;
        let field = |name: &str| table.get(name);
        let kind = field("kind").ok_or("`kind` is required")?;
        let (_, kind_kind, ..) = ROUTE_KEYS[0];
        kind_kind.check(kind).map_err(|e| format!("`kind`: {e}"))?;
        let kind = kind.as_str().unwrap_or_default();
        for (key, v) in table {
            let Some((_, k, used_by, _)) = ROUTE_KEYS.iter().find(|(name, ..)| *name == key) else {
                return Err(format!("unknown route key `{key}`"));
            };
            if *used_by != "all" && *used_by != format!("`{kind}`") {
                return Err(format!("`{key}` does not apply to a `{kind}` route"));
            }
            k.check(v).map_err(|e| format!("`{key}`: {e}"))?;
        }
        let string = |name| field(name).and_then(Value::as_str).map(str::to_owned);
        Ok(match kind {
            "socket" => Self::Socket {
                path: string("path").filter(|p| !p.is_empty()),
            },
            "bridge" => {
                let command =
                    field("command").ok_or("`command` is required for a `bridge` route")?;
                let command: Vec<String> = Vec::parse(command)?;
                if command.is_empty() {
                    return Err("`command` must not be empty".into());
                }
                Self::Bridge { command }
            }
            _ => {
                let address = field("address").ok_or("`address` is required for a `tcp` route")?;
                Self::Tcp {
                    address: HostPort::parse(address)?,
                }
            }
        })
    }
}

/// A host's routes, tried in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Routes(pub Vec<Route>);

impl ConfigValue for Routes {
    const KIND: Kind = Kind::Routes;
    fn parse(value: &Value) -> Result<Self, String> {
        Route::parse_all(value).map(Self)
    }
}
