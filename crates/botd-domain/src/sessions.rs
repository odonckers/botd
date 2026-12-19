//! What a bot's agent asks of plain sessions through `bot`, and what comes
//! of it.
//!
//! One tool per verb: `start_session` opens a session, `list_sessions` lists
//! them, and `read_session`, `message_session` and `stop_session` reach one. The engine checks a call against the
//! `sessions` key of the bot the agent runs for before it does anything. A
//! call carries no author: who asks is what the server knows of the
//! connection.

use serde::{Deserialize, Serialize};

use crate::id::{DecisionId, ThreadId, Timestamp};
use crate::rejection::Rejection;
use crate::text::TextField;
use crate::thread::{Thread, TurnPhase};
use crate::{HarnessContent, ItemContent, TurnOutcome};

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

/// The name of the tool that reads a session.
pub const READ_SESSION: &str = "read_session";

/// The name of the tool that sends a message into a session.
pub const MESSAGE_SESSION: &str = "message_session";

/// The name of the tool that stops a session's work.
pub const STOP_SESSION: &str = "stop_session";

/// How many messages `read_session` answers with when the call says no number.
pub const READ_DEFAULT: usize = 20;

/// The most messages `read_session` answers with.
pub const READ_LIMIT: usize = 50;

/// The most characters of one message `read_session` answers with.
pub const READ_TEXT_LIMIT: usize = 1_500;

/// The most characters of messages `read_session` answers with, as JSON
/// writes them.
pub const READ_BUDGET: usize = 12_000;

/// What `read_session` is asked.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReadSession {
    /// The id of the plain session.
    pub session: ThreadId,
    /// How many messages at most: 1 to 50, and 20 when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl ReadSession {
    /// The number of messages asked for, or why it is not one.
    pub fn count(&self) -> Result<usize, String> {
        match self.limit {
            None => Ok(READ_DEFAULT),
            Some(n) if (1..=READ_LIMIT).contains(&n) => Ok(n),
            Some(_) => Err(format!("The limit must be from 1 to {READ_LIMIT}.")),
        }
    }
}

/// What `message_session` is asked.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MessageSession {
    /// The id of the plain session.
    pub session: ThreadId,
    /// The message, of at most 20,000 characters together with the line that
    /// says which bot sent it.
    pub text: String,
}

/// What `stop_session` is asked.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StopSession {
    /// The id of the plain session.
    pub session: ThreadId,
}

/// What a session is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// A turn has started and has not ended.
    Running,
    /// No turn runs, and one waits.
    Queued,
    Idle,
}

/// Who said a message.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SessionRole {
    User,
    Assistant,
}

/// One message of a session's transcript.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionMessage {
    pub role: SessionRole,
    pub text: String,
    /// The text was longer than [`READ_TEXT_LIMIT`] and is cut.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// The session `read_session` describes.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionHeader {
    pub id: ThreadId,
    pub title: String,
    /// The root of the project the session runs in.
    pub project: String,
    pub archived: bool,
    /// Whether the bot that asks opened the session.
    pub opened_by_you: bool,
    pub state: SessionState,
    /// How the last turn that ended ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<String>,
}

/// What `read_session` answers: the session and its latest messages.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionRead {
    pub session: SessionHeader,
    /// Oldest first.
    pub messages: Vec<SessionMessage>,
    /// How many messages the answer leaves out, over the limit or the budget.
    pub omitted: usize,
}

impl SessionRead {
    /// The session `thread` holds, as `read_session` shows it to a bot with
    /// `count` messages at most. `project` is the root of the session's
    /// project.
    pub fn of(
        thread: &Thread,
        id: ThreadId,
        project: String,
        opened_by_you: bool,
        count: usize,
    ) -> Self {
        let said: Vec<(SessionRole, &str)> = thread
            .items()
            .iter()
            .filter_map(|item| match item.content() {
                ItemContent::UserMessage(m) => Some((SessionRole::User, m.text.as_str())),
                ItemContent::Harness(HarnessContent::AssistantMessage { text }) => {
                    Some((SessionRole::Assistant, text.as_str()))
                }
                ItemContent::Harness(_) => None,
            })
            .collect();
        let mut kept = Vec::new();
        let mut used = 0;
        for (role, text) in said.iter().rev().take(count) {
            let cut = text.chars().count() > READ_TEXT_LIMIT;
            let text: String = text.chars().take(READ_TEXT_LIMIT).collect();
            let size = serde_json::to_string(&text).map_or(usize::MAX, |t| t.len());
            if used + size > READ_BUDGET {
                break;
            }
            used += size;
            kept.push(SessionMessage {
                role: *role,
                text,
                truncated: cut,
            });
        }
        let omitted = said.len() - kept.len();
        kept.reverse();
        let state = if thread.in_flight_turn().is_some() {
            SessionState::Running
        } else if thread
            .next_queued_turn()
            .is_some_and(|t| t.phase() == TurnPhase::Queued)
        {
            SessionState::Queued
        } else {
            SessionState::Idle
        };
        let last_outcome = thread
            .turns()
            .iter()
            .rev()
            .find(|t| t.phase().is_terminal())
            .map(|t| {
                match t.outcome() {
                    Some(TurnOutcome::Completed) => "completed",
                    Some(TurnOutcome::Failed { .. }) => "failed",
                    Some(TurnOutcome::Interrupted) => "interrupted",
                    None => "cancelled",
                }
                .to_owned()
            });
        Self {
            session: SessionHeader {
                id,
                title: thread.title().to_owned(),
                project,
                archived: thread.is_archived(),
                opened_by_you,
                state,
                last_outcome,
            },
            messages: kept,
            omitted,
        }
    }
}

/// What `message_session` answers.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionMessaged {
    pub queued: bool,
}

/// What `stop_session` answers.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionStopped {
    /// Whether anything ran or waited.
    pub stopped: bool,
}
