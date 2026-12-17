//! What a memory is: its kind, where it came from, and the mind it is in.

use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::times;

/// What sort of memory it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Episode,
    Fact,
    Intent,
    Trait,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Episode => "episode",
            Self::Fact => "fact",
            Self::Intent => "intent",
            Self::Trait => "trait",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "episode" => Self::Episode,
            "fact" => Self::Fact,
            "intent" => Self::Intent,
            "trait" => Self::Trait,
            _ => return None,
        })
    }
}

/// Where a memory came from, which sets the trust Priming shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserStated => "user_stated",
            Self::Conversation => "conversation",
            Self::Inferred => "inferred",
            Self::Consolidated => "consolidated",
            Self::Tool => "tool",
            Self::Web => "web",
            Self::OtherAgent => "other_agent",
            Self::Imported => "imported",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "user_stated" => Self::UserStated,
            "conversation" => Self::Conversation,
            "inferred" => Self::Inferred,
            "consolidated" => Self::Consolidated,
            "tool" => Self::Tool,
            "web" => Self::Web,
            "other_agent" => Self::OtherAgent,
            "imported" => Self::Imported,
            _ => return None,
        })
    }

    pub fn trust(self) -> &'static str {
        match self {
            Self::UserStated => "t1_verified_user",
            Self::Conversation | Self::Inferred | Self::Consolidated => "t2_agent",
            Self::Tool => "t3_tool_or_doc",
            Self::Web | Self::OtherAgent | Self::Imported => "t4_untrusted",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrittenBy {
    Agent,
    Person,
}

impl WrittenBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Person => "person",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "agent" => Some(Self::Agent),
            "person" => Some(Self::Person),
            _ => None,
        }
    }
}

/// A mind's name: an agent's, or `person`. It is also the name of the
/// mind's folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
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

/// One memory, as its file says.
#[derive(Debug, Clone, PartialEq)]
pub struct Memory {
    pub id: Uuid,
    pub mind: Mind,
    pub kind: Kind,
    pub content: String,
    pub pinned: bool,
    pub channel_id: Option<Uuid>,
    pub subject_ids: Vec<Uuid>,
    pub valid_to: Option<OffsetDateTime>,
    pub source_type: SourceType,
    pub written_by: WrittenBy,
    pub recorded_at: OffsetDateTime,
    /// The file's change time.
    pub updated_at: OffsetDateTime,
    pub payload: Map<String, Value>,
    /// The memories a turn's reply cited, for an episode.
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

    /// The memory protocol's memory object.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id.to_string(),
            "mind": self.mind.as_str(),
            "kind": self.kind.as_str(),
            "content": self.content,
            "pinned": self.pinned,
            "channel_id": self.channel_id.map(|id| id.to_string()),
            "subject_ids": self.subject_ids.iter().map(Uuid::to_string).collect::<Vec<_>>(),
            "valid_to": self.valid_to.map(times::format),
            "source_type": self.source_type.as_str(),
            "written_by": self.written_by.as_str(),
            "recorded_at": times::format(self.recorded_at),
            "updated_at": times::format(self.updated_at),
            "payload": self.payload,
        })
    }
}
