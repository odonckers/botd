//! What a bot's agent asks of plain sessions through `bot`, and what comes
//! of it.
//!
//! Two tools, one per verb: `start_session` opens a session and
//! `list_sessions` lists them. The engine checks a call against the
//! `sessions` key of the bot the agent runs for before it does anything. A
//! call carries no author: who asks is what the server knows of the
//! connection.

use serde::{Deserialize, Serialize};

use crate::id::{DecisionId, ThreadId, Timestamp};
use crate::rejection::Rejection;
use crate::text::TextField;

/// The name of the tool that opens a session.
pub const START_SESSION: &str = "start_session";

/// The name of the tool that lists sessions.
pub const LIST_SESSIONS: &str = "list_sessions";

/// The most sessions `list_sessions` answers with.
pub const LIST_SESSIONS_LIMIT: usize = 100;

/// The most open sessions one bot may have opened: not archived, with a turn
/// running or waiting.
pub const OPEN_SESSIONS_LIMIT: usize = 3;

/// What `start_session` is asked: open a session on the project at
/// `project`, an absolute folder on the server's machine, and start it
/// working on `prompt`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StartSession {
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub prompt: String,
}

impl StartSession {
    /// Whether every text of the call is within the limits that keep what
    /// the person is shown, and what the log keeps, to a size, and the
    /// folder and the title are one line each.
    pub fn check(&self) -> Result<(), Rejection> {
        TextField::Path.require_line(&self.project)?;
        if let Some(title) = &self.title {
            TextField::Title.check(title)?;
            TextField::Title.no_control(title)?;
        }
        TextField::Prompt.require(&self.prompt)?;
        TextField::Prompt.no_control_in_prose(&self.prompt)
    }
}

/// What `start_session` did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SessionStarted {
    /// The session was opened. Opening the same session again, in the same
    /// turn, names the same thread.
    Started { thread: ThreadId },
    /// The call waits for the person's yes in the decision queue, which holds
    /// the whole step.
    Waiting { decision: DecisionId },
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

/// What `list_sessions` answers: the sessions the bot may see.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionList {
    pub sessions: Vec<SessionRow>,
}
