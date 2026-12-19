//! Presence, notifier registration and the notification a server pushes.
//! The rules are in `docs/specs/wire/notifications.md`.

use botd_domain::{DecisionId, RequestId, TaskId, ThreadId, Timestamp};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How a front end is used, as it reports it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    /// Focused, and the person has just used it. Counts as in use for the
    /// server's `[notify] idle_after`, and is sent again on input.
    Focused,
    /// Open and not focused.
    Background,
    /// The front end knows the person is away.
    Idle,
}

/// What a server may notify about.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum NotifiedEvent {
    /// Something waits on the person.
    Decision,
    TaskFinished,
    TaskFailed,
    TurnFinished,
    TurnFailed,
}

/// What waits on the person. It carries what a person needs to read the
/// ask and what a front end needs to find it, and never a way to answer.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Ask {
    /// A decision an agent raised, or an attention item.
    Decision {
        id: DecisionId,
        question: String,
        choices: Vec<String>,
    },
    /// A harness approval or question.
    Request {
        id: RequestId,
        question: String,
        choices: Vec<String>,
    },
}

impl Ask {
    pub fn question(&self) -> &str {
        match self {
            Self::Decision { question, .. } | Self::Request { question, .. } => question,
        }
    }
}

/// One notification, as the server pushes it and as a `command` or
/// `webhook` notifier receives it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Notification {
    pub event: NotifiedEvent,
    /// When it happened.
    pub at: Timestamp,
    /// One line, at most 120 characters.
    pub title: String,
    /// The task's summary, its failure reason, or a turn's failure message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The name of the bot the event is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    /// Present for `decision` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
}

/// The `notification` frame.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct NotificationFrame {
    pub notification: Notification,
}
