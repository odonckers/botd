//! What a memory is: its kind, where it came from, and the mind it is in.

use serde::de::DeserializeOwned;
use serde::de::value::{Error as WordError, StrDeserializer};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::times;

/// The protocol's word for a value serde writes as a string, such as a
/// [`Kind`].
pub fn word(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(word)) => word,
        _ => unreachable!("a unit variant serializes as its word"),
    }
}

/// The value a word names, or `None` for a word it does not know.
pub fn from_word<T: DeserializeOwned>(word: &str) -> Option<T> {
    T::deserialize(StrDeserializer::<WordError>::new(word)).ok()
}

/// What sort of memory it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Episode,
    Fact,
    Intent,
    Trait,
}

/// Where a memory came from, which sets the trust Priming shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceType {
    UserStated,
    Conversation,
    Inferred,
    Consolidated,
    Tool,
    Web,
    OtherAgent,
    Imported,
}

impl SourceType {
    pub fn trust(self) -> &'static str {
        match self {
            Self::UserStated => "t1_verified_user",
            Self::Conversation | Self::Inferred | Self::Consolidated => "t2_agent",
            Self::Tool => "t3_tool_or_doc",
            Self::Web | Self::OtherAgent | Self::Imported => "t4_untrusted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WrittenBy {
    Agent,
    Person,
}

/// A mind's name: an agent's, or `person`. It is also the name of the
/// mind's folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Mind(String);

impl Mind {
    const PERSON: &'static str = "person";

    /// An agent name: 1 to 64 lowercase ASCII letters, digits and `-`.
    /// `person` passes too; it names the person's mind.
    pub fn parse(s: &str) -> Option<Self> {
        let valid = (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        valid.then(|| Self(s.to_owned()))
    }

    pub fn person() -> Self {
        Self(Self::PERSON.to_owned())
    }

    pub fn is_person(&self) -> bool {
        self.0 == Self::PERSON
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One memory, as its file says. It serializes as the memory protocol's
/// memory object.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Memory {
    pub id: Uuid,
    pub mind: Mind,
    pub kind: Kind,
    pub content: String,
    pub pinned: bool,
    pub channel_id: Option<Uuid>,
    pub subject_ids: Vec<Uuid>,
    #[serde(serialize_with = "times::serialize_option")]
    pub valid_to: Option<OffsetDateTime>,
    pub source_type: SourceType,
    pub written_by: WrittenBy,
    #[serde(serialize_with = "times::serialize")]
    pub recorded_at: OffsetDateTime,
    /// The file's change time.
    #[serde(serialize_with = "times::serialize")]
    pub updated_at: OffsetDateTime,
    pub payload: Map<String, Value>,
    /// The memories a turn's reply cited, for an episode.
    #[serde(skip)]
    pub cited_ids: Vec<Uuid>,
}

impl Memory {
    /// Whether its `valid_to` has passed. An intent never expires: it
    /// becomes overdue.
    pub fn expired(&self, now: OffsetDateTime) -> bool {
        self.kind != Kind::Intent && self.valid_to.is_some_and(|end| end < now)
    }

    pub fn overdue(&self, now: OffsetDateTime) -> bool {
        self.kind == Kind::Intent && self.valid_to.is_some_and(|end| end < now)
    }
}
