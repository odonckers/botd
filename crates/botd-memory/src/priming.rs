//! Priming's request and answer, and `remember`'s body, as the memory
//! protocol carries them on `POST /v1/prime` and `POST /v1/memories`.
//!
//! A field this build does not know is ignored, as Priming requires of a
//! harness.

use botd_domain::MemoryId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What a harness asks before a model turn.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PrimeRequest {
    /// Where the reply will be read. Left out, the server uses the agent's
    /// default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Uuid>,
    pub event: PrimeEvent,
    pub budget: Budget,
    /// The hash of the standing text the harness holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing_hash: Option<String>,
}

/// What just arrived.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct PrimeEvent {
    /// 1 to 20,000 characters, in the words it came in.
    pub text: String,
    pub kind: EventKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subject_ids: Vec<Uuid>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// A person wrote.
    #[default]
    Message,
    /// A scheduled task came due.
    Routine,
    /// Something else happened.
    Event,
}

/// Tokens for each layer, 0 to 20,000 each.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Budget {
    pub standing: u32,
    pub cued: u32,
    pub recent: u32,
}

impl Default for Budget {
    /// Priming's defaults.
    fn default() -> Self {
        Self {
            standing: 1500,
            cued: 1500,
            recent: 500,
        }
    }
}

/// A priming: memory in three layers, ready for the prompt.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct PrimeAnswer {
    pub standing: Standing,
    pub cued: Layer,
    pub recent: Layer,
    pub left_out: LeftOut,
    pub decision_id: String,
    pub context_hash: String,
    pub policy_version: String,
}

/// The standing layer. With `unchanged`, the text the harness holds under
/// `hash` is still current, and `text` and `items` are absent.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Standing {
    pub hash: String,
    #[serde(default)]
    pub unchanged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
}

/// The cued or recent layer.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Layer {
    /// The rendered memory block, or empty.
    pub text: String,
    #[serde(default)]
    pub items: Vec<Item>,
}

/// How many memories each layer left out for want of budget.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct LeftOut {
    pub standing: u32,
    pub cued: u32,
    pub recent: u32,
}

/// One memory in a layer.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: MemoryId,
    /// What the model cites.
    #[serde(rename = "ref")]
    pub reference: String,
    pub kind: String,
    pub content: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    pub source: Source,
    #[serde(default)]
    pub valid_to: Option<String>,
    #[serde(default)]
    pub overdue: bool,
    pub tokens: u32,
}

/// Where a memory came from.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Source {
    pub source_type: String,
    pub source_trust: String,
    pub recorded_at: String,
    pub written_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mind: Option<SourceMind>,
}

/// The mind a memory is in: `person`, `agent` with its id, or a shared
/// mind with its id and name.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct SourceMind {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A memory to store in the agent's mind. A turn is an `episode` with
/// `source_type` `conversation` and a payload of
/// `{"prime": "<decision_id>", "cited": ["<ref>"]}`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Remember {
    pub content: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subject_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}
