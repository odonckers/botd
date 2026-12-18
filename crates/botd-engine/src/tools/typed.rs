//! Config values in a tool's arguments, read as the type the config says.
//!
//! An agent that writes a bot's file does not write TOML: it names values,
//! and each is parsed by the rule of the config key it will be written to,
//! so a value the loader would refuse is refused when the arguments are
//! read, in the loader's own words. The text the agent sent is kept, so the
//! arguments serialize back to what was sent.

use std::borrow::Cow;

use botd_config::value::{Scalar, StrRule};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A config value of type `T`, and the text it was read from.
#[derive(Clone, Debug)]
pub(super) struct Typed<T> {
    text: String,
    value: T,
}

impl<T: Scalar> Typed<T> {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        Ok(Self {
            value: T::parse_str(text)?,
            text: text.to_owned(),
        })
    }

    pub(super) const fn get(&self) -> &T {
        &self.value
    }
}

impl<'de, T: Scalar> Deserialize<'de> for Typed<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(D::Error::custom)
    }
}

impl<T> Serialize for Typed<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.text)
    }
}

impl<T: Scalar> JsonSchema for Typed<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Typed")
    }

    /// A string, and the values the config key takes when it takes a few.
    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        match T::RULE {
            StrRule::OneOf(values) => json_schema!({"type": "string", "enum": values}),
            _ => json_schema!({"type": "string"}),
        }
    }
}
