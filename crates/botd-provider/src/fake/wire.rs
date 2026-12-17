//! The fake provider's stdio protocol: one JSON object per line each way.
//! It is the fake's own, as a real CLI has its own; the session maps it to
//! normalized events the way a real adapter maps native frames.

use botd_domain::{DeltaChannel, ItemOutcome, ProviderContent, RequestDetails, TurnOutcome, Usage};
use serde::{Deserialize, Serialize};

/// What the session sends the fake. Every message carries an id the fake
/// acknowledges.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    EnsureThread { resume: Option<String> },
    StartTurn { text: String },
    Interrupt,
    Answer { request: String, option: String },
}

/// What the fake writes.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "ev", rename_all = "snake_case")]
pub enum Out {
    /// The first line, once the fake is ready for requests.
    Hello {
        pid: u32,
    },
    Ack {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Started,
    Item {
        id: String,
        content: ProviderContent,
        outcome: Option<ItemOutcome>,
    },
    Closed {
        id: String,
        outcome: ItemOutcome,
    },
    Delta {
        item: String,
        channel: DeltaChannel,
        text: String,
    },
    Request {
        id: String,
        details: RequestDetails,
    },
    Usage {
        usage: Usage,
    },
    Ended {
        outcome: TurnOutcome,
        prompt_dropped: bool,
        /// The native thread can take no other turn.
        #[serde(default)]
        broken: bool,
    },
    /// A completed message the session reports for another thread.
    Stray {
        id: String,
        text: String,
    },
    /// The session forgets the turn; the fake exits next.
    Vanish,
}
