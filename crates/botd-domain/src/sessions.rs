//! What a bot's agent asks of plain sessions through `bot`, and what comes
//! of it.
//!
//! The server checks a call against the `sessions` key of the bot the agent
//! runs for before it does anything. A call carries no author: who asks is
//! what the server knows of the connection.

use serde::{Deserialize, Serialize};

use crate::id::{DecisionId, ThreadId, Timestamp};
use crate::rejection::Rejection;
use crate::text::TextField;

/// What an agent asks of plain sessions.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum SessionCall {
    /// Opens a session on the project at `project`, an absolute folder on
    /// the server's machine, and starts it working on `prompt`.
    Start {
        project: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        prompt: String,
    },
    /// Lists every plain session, newest first.
    List,
}

impl SessionCall {
    /// Whether every text of the call is within the limits that keep what
    /// the person is shown, and what the log keeps, to a size.
    pub fn check(&self) -> Result<(), Rejection> {
        match self {
            Self::Start {
                project,
                title,
                prompt,
            } => {
                TextField::SettingKey.require(project)?;
                if let Some(title) = title {
                    TextField::Title.check(title)?;
                }
                TextField::Prompt.check(prompt)
            }
            Self::List => Ok(()),
        }
    }
}

/// One plain session in a list.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionRow {
    pub id: ThreadId,
    pub title: String,
    /// The root of the project the session runs in.
    pub project: String,
    pub last_activity_at: Timestamp,
}

/// What a call did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SessionOutcome {
    /// The session was opened. Opening the same session again, in the same
    /// turn, names the same thread.
    Started { thread: ThreadId },
    /// The call waits for the person's yes in the decision queue, which holds
    /// the whole step.
    Waiting { decision: DecisionId },
    /// The sessions the bot may see.
    Listed { sessions: Vec<SessionRow> },
}
