//! A change to a setting, a bot's file or a soul, as a client or an agent
//! asks for it over `bot`.
//!
//! The server checks it against the caller's access and the config schema
//! before it writes anything. A change carries no author: who asked is what
//! the server knows of the connection.

use serde::{Deserialize, Serialize};

use crate::id::DecisionId;
use crate::memory::BotName;
use crate::rejection::Rejection;
use crate::text::TextField;

/// The name of the tool that changes a setting, a bot's file or a soul.
pub const CONFIGURE: &str = "configure";

/// The file a key is in.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "file", rename_all = "snake_case")]
pub enum ConfigFile {
    /// `config.toml`.
    Settings,
    /// A bot's file, `bots/<name>.toml`.
    Bot { name: BotName },
    /// A preset file, `presets/<name>.toml`. The name is checked by the
    /// server, which knows what a preset may be called.
    Preset { name: String },
}

/// What is asked to change.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum ConfigChange {
    /// Writes a key, reading `value` as the key's type: a string as typed
    /// (or a quoted TOML string), an array as TOML or comma-separated
    /// items, anything else as TOML.
    Set {
        #[serde(flatten)]
        file: ConfigFile,
        key: String,
        value: String,
    },
    /// Removes a key, so its default applies.
    Unset {
        #[serde(flatten)]
        file: ConfigFile,
        key: String,
    },
    /// Replaces a bot's soul, the whole text.
    Soul { bot: BotName, text: String },
}

impl ConfigChange {
    /// Whether every text of the change is within the limits that keep what
    /// the person is shown, and what the log keeps, to a size.
    pub fn check(&self) -> Result<(), Rejection> {
        match self {
            Self::Set { key, value, .. } => {
                TextField::SettingKey.require(key)?;
                TextField::Setting.check(value)
            }
            Self::Unset { key, .. } => TextField::SettingKey.require(key),
            Self::Soul { text, .. } => TextField::Soul.check(text),
        }
    }
}

/// What a change did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ConfigOutcome {
    /// The file was written. `diff` is what changed, in lines that start with
    /// a space, `-` or `+`.
    Changed { diff: String },
    /// The file already said so, and nothing was written.
    Unchanged,
    /// The change waits for the person's yes in the decision queue, which
    /// holds the whole change.
    Waiting { decision: DecisionId },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_change_is_the_json_an_agent_writes() {
        let bot = BotName::new("scout").unwrap();
        for (change, json) in [
            (
                ConfigChange::Set {
                    file: ConfigFile::Settings,
                    key: "schedule.missed".to_owned(),
                    value: "skip".to_owned(),
                },
                json!({"change": "set", "file": "settings", "key": "schedule.missed", "value": "skip"}),
            ),
            (
                ConfigChange::Unset {
                    file: ConfigFile::Bot { name: bot.clone() },
                    key: "access.talk_to".to_owned(),
                },
                json!({"change": "unset", "file": "bot", "name": "scout", "key": "access.talk_to"}),
            ),
            (
                ConfigChange::Set {
                    file: ConfigFile::Preset {
                        name: "review".to_owned(),
                    },
                    key: "permission_mode".to_owned(),
                    value: "approval_required".to_owned(),
                },
                json!({"change": "set", "file": "preset", "name": "review",
                       "key": "permission_mode", "value": "approval_required"}),
            ),
            (
                ConfigChange::Soul {
                    bot,
                    text: "Be brief.".to_owned(),
                },
                json!({"change": "soul", "bot": "scout", "text": "Be brief."}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&change).unwrap(), json);
            assert_eq!(
                serde_json::from_value::<ConfigChange>(json).unwrap(),
                change
            );
        }
    }

    #[test]
    fn a_change_too_long_or_with_no_key_is_refused() {
        let long = ConfigChange::Set {
            file: ConfigFile::Settings,
            key: "x".to_owned(),
            value: "v".repeat(crate::SETTING_LIMIT + 1),
        };
        assert!(long.check().is_err());
        let keyless = ConfigChange::Unset {
            file: ConfigFile::Settings,
            key: String::new(),
        };
        assert!(keyless.check().is_err());
    }
}
