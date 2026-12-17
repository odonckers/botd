//! The curation calls of the memory protocol, as botd carries them from a
//! front end to the memory server and back: what a person needs to see and
//! fix what a bot remembers.
//!
//! Strings the memory server owns (a memory's kind, its source, its times)
//! stay as the server wrote them, so a server that adds a kind or a source
//! loses nothing on the way through.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::MemoryId;

/// A bot's name as the memory server knows the bot's agent: 1 to 64
/// lowercase ASCII letters, digits and `-`, and never `person`, which names
/// the person's mind.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(
    feature = "schema",
    schemars(extend("pattern" = "^[a-z0-9-]{1,64}$", "not" = {"const": "person"}))
)]
#[serde(try_from = "String", into = "String")]
pub struct BotName(String);

impl BotName {
    pub fn new(name: &str) -> Result<Self, String> {
        let shaped = (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !shaped {
            return Err(format!(
                "`{name}` is not a bot name: 1 to 64 lowercase letters, digits and `-`"
            ));
        }
        if name == "person" {
            return Err("`person` names the person's mind, not a bot".to_owned());
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::str::FromStr for BotName {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        Self::new(name)
    }
}

impl TryFrom<String> for BotName {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Self::new(&name)
    }
}

impl From<BotName> for String {
    fn from(name: BotName) -> Self {
        name.0
    }
}

impl fmt::Display for BotName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Which mind a curation call acts on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Mind {
    /// The named bot's own mind.
    #[default]
    Bot,
    /// The person's mind, which every bot reads.
    Person,
}

/// One curation call and its arguments. Its `call` names it.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum MemoryCall {
    /// What the memory server offers. Every server answers it.
    Capabilities,
    /// A page of memories, newest first, or best match first with `text`.
    List(MemoryQuery),
    /// One memory.
    Read { id: MemoryId },
    /// Changes the fields `change` holds.
    Edit { id: MemoryId, change: MemoryChange },
    /// Makes a memory stand in every priming of the bot.
    Pin { id: MemoryId },
    /// Lets a pinned memory go.
    Unpin { id: MemoryId },
    /// Takes a memory out of every layer and every list.
    Forget { id: MemoryId },
    /// The mind as Markdown files.
    Export,
    /// Adds Markdown files to the mind. A file whose id the mind holds
    /// replaces that memory.
    Import { files: Vec<MemoryFile> },
}

impl MemoryCall {
    /// The name the memory server lists in its capabilities for this call,
    /// or `None` for `capabilities`, which every server answers.
    pub fn capability(&self) -> Option<&'static str> {
        Some(match self {
            Self::Capabilities => return None,
            Self::List(_) => "list",
            Self::Read { .. } => "read",
            Self::Edit { .. } => "edit",
            Self::Pin { .. } | Self::Unpin { .. } => "pin",
            Self::Forget { .. } => "forget",
            Self::Export => "export",
            Self::Import { .. } => "import",
        })
    }

    /// Whether the call only reads the mind.
    pub fn reads_only(&self) -> bool {
        matches!(
            self,
            Self::Capabilities | Self::List(_) | Self::Read { .. } | Self::Export
        )
    }
}

/// Which memories a list holds.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryQuery {
    /// Only these kinds. Empty for every kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
    /// Only pinned memories.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Only memories whose text matches these words, best match first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// At most this many, 1 to 500. The server's default is 50.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u16>,
    /// The `next` of the page before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// The fields an edit changes. A field left out stays as it is.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject_ids: Option<Vec<Uuid>>,
    /// When it stops holding, as an ISO 8601 time. `null` clears it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub valid_to: Option<Option<String>>,
}

/// A field that is present, even as `null`.
#[expect(
    clippy::option_option,
    reason = "PATCH tells a field left out from one set to null"
)]
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

/// One memory, as the memory server holds it.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Memory {
    pub id: MemoryId,
    /// The bot's name, or `person`.
    pub mind: String,
    /// `episode`, `fact`, `intent`, `trait`, or another the server knows.
    pub kind: String,
    pub content: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub channel_id: Option<Uuid>,
    #[serde(default)]
    pub subject_ids: Vec<Uuid>,
    /// When it stops holding, ISO 8601.
    #[serde(default)]
    pub valid_to: Option<String>,
    /// Where it came from, such as `user_stated` or `conversation`.
    #[serde(default)]
    pub source_type: String,
    /// `agent` or `person`.
    #[serde(default)]
    pub written_by: String,
    /// ISO 8601.
    #[serde(default)]
    pub recorded_at: String,
    /// ISO 8601. Changes on every edit, pin and unpin.
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub payload: serde_json::Value,
}

/// One memory as a Markdown file with TOML front matter, at a relative
/// path that uses `/`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryFile {
    pub path: String,
    pub content: String,
}

/// What the memory server answered.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum MemoryAnswer {
    /// Answers `capabilities`.
    Capabilities(MemoryServerInfo),
    /// Answers `list`.
    Page(MemoryPage),
    /// Answers `read`, `edit`, `pin` and `unpin`.
    Memory { memory: Memory },
    /// Answers `forget`.
    Forgotten,
    /// Answers `export`.
    Exported(MemoryExport),
    /// Answers `import`.
    Imported(MemoryImport),
    /// The memory server refused the call. `message` is its sentence for a
    /// person, to show as it is.
    Refused {
        code: MemoryRefusal,
        message: String,
    },
}

/// A page of memories, as the memory protocol's `list` answers it.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryPage {
    pub memories: Vec<Memory>,
    /// The cursor of the next page, absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

/// A mind as Markdown files, as `export` answers it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryExport {
    pub files: Vec<MemoryFile>,
}

/// What `import` did: how many files it imported, and the files it
/// refused with why.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryImport {
    pub imported: u64,
    #[serde(default)]
    pub refused: Vec<RefusedFile>,
}

/// A file an import left out.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RefusedFile {
    pub path: String,
    pub message: String,
}

/// Why the memory server refused a call, by the memory protocol's error
/// codes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MemoryRefusal {
    BadRequest,
    /// Over TCP, no token for the bot, or one the server does not know.
    Unauthorized,
    Forbidden,
    NotFound,
    /// An import holds two files with one id. Nothing was written.
    Conflict,
    /// A code this build does not know.
    #[serde(other)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    Unknown,
}

/// What a memory server says of itself.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryServerInfo {
    /// The memory protocol version it follows.
    pub protocol: String,
    /// The Priming version its `prime` follows.
    pub priming: String,
    /// Its name and version, for a person to read. Nothing branches on it.
    pub server: MemoryServerName,
    /// The calls it offers. `pin` covers pin and unpin.
    pub calls: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MemoryServerName {
    pub name: String,
    pub version: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_name_is_short_lowercase_and_never_person() {
        assert!(BotName::new("scout-2").is_ok());
        for bad in ["", "Scout", "a b", "person", "x\r\nMemory-Agent: y"] {
            assert!(BotName::new(bad).is_err(), "{bad:?}");
        }
        assert!(BotName::new(&"a".repeat(64)).is_ok());
        assert!(BotName::new(&"a".repeat(65)).is_err());
        assert!(serde_json::from_str::<BotName>("\"person\"").is_err());
    }

    #[test]
    fn an_edit_tells_a_cleared_end_from_one_left_alone() {
        let clear: MemoryChange = serde_json::from_str(r#"{"valid_to":null}"#).unwrap();
        assert_eq!(clear.valid_to, Some(None));
        let alone: MemoryChange = serde_json::from_str("{}").unwrap();
        assert_eq!(alone.valid_to, None);
        assert_eq!(
            serde_json::to_string(&clear).unwrap(),
            r#"{"valid_to":null}"#
        );
    }
}
