//! A thread stream's serialized form, as a snapshot carries it, and the
//! window a snapshot takes of a long thread.
//!
//! The form holds the records (turns, items, requests) and leaves out what
//! they imply: the index, the per-turn open lists, the queue head and the
//! last started turn. Reading the form back rebuilds those, so a stream read
//! from a snapshot folds later events exactly as the stream it was taken of.

use serde::{Deserialize, Serialize};

use crate::id::{BotId, ItemId, ProfileId, ProjectId, StreamVersion, ThreadId, Timestamp};
use crate::vocab::{
    ItemResult, ModelSelection, PermissionMode, ThreadOrigin, ThreadRole, Tools, TurnCheckpoint,
    TurnOutcome,
};

use super::inbox::InboxEntry;
use super::state::{Indexed, Item, NativeBinding, Request, Thread, ThreadStream, Turn, TurnState};
use super::{Decision, GatedTool};

/// A turn's state on the wire, tagged by `phase`. A running turn with an
/// open request reads as `running`; its open request says it waits.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "TurnState"))]
#[serde(tag = "phase", rename_all = "snake_case")]
pub(super) enum TurnStateForm {
    Queued,
    Starting,
    Running,
    Finishing {
        outcome: TurnOutcome,
    },
    Settled {
        outcome: TurnOutcome,
        checkpoint: TurnCheckpoint,
    },
    Cancelled,
}

impl From<TurnState> for TurnStateForm {
    fn from(state: TurnState) -> Self {
        match state {
            TurnState::Queued => Self::Queued,
            TurnState::Starting => Self::Starting,
            TurnState::Running => Self::Running,
            TurnState::Finishing(outcome) => Self::Finishing { outcome },
            TurnState::Settled(outcome, checkpoint) => Self::Settled {
                outcome,
                checkpoint,
            },
            TurnState::Cancelled => Self::Cancelled,
        }
    }
}

impl From<TurnStateForm> for TurnState {
    fn from(form: TurnStateForm) -> Self {
        match form {
            TurnStateForm::Queued => Self::Queued,
            TurnStateForm::Starting => Self::Starting,
            TurnStateForm::Running => Self::Running,
            TurnStateForm::Finishing { outcome } => Self::Finishing(outcome),
            TurnStateForm::Settled {
                outcome,
                checkpoint,
            } => Self::Settled(outcome, checkpoint),
            TurnStateForm::Cancelled => Self::Cancelled,
        }
    }
}

/// A thread's records on the wire.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "Thread"))]
pub(super) struct ThreadForm {
    id: ThreadId,
    project: ProjectId,
    title: String,
    profile: ProfileId,
    model: ModelSelection,
    permission_mode: PermissionMode,
    #[serde(default)]
    tools: Tools,
    #[serde(default)]
    origin: ThreadOrigin,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ask_before: Vec<GatedTool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opened_by: Option<BotId>,
    #[serde(default, skip_serializing_if = "ThreadRole::is_session")]
    role: ThreadRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native: Option<NativeBinding>,
    archived: bool,
    created_at: Timestamp,
    last_activity_at: Timestamp,
    /// Turns in order. A snapshot may leave out the oldest; the first
    /// turn's `ordinal` says how many came before it.
    turns: Vec<Turn>,
    /// What the thread was given to read, oldest first. A snapshot may leave
    /// out the items it delivered long ago.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inbox: Vec<InboxEntry>,
    /// The decisions the thread raised, oldest first. A snapshot may leave
    /// out those that are over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    decisions: Vec<Decision>,
    /// The items of those turns, in the order they were first recorded.
    items: Vec<Item>,
    /// The requests of those turns, in the order they were opened.
    requests: Vec<Request>,
}

impl From<Thread> for ThreadForm {
    fn from(thread: Thread) -> Self {
        Self {
            id: thread.id,
            project: thread.project,
            title: thread.title,
            profile: thread.profile,
            model: thread.model,
            permission_mode: thread.permission_mode,
            tools: thread.tools,
            origin: thread.origin,
            ask_before: thread.ask_before,
            opened_by: thread.opened_by,
            role: thread.role,
            native: thread.native,
            archived: thread.archived,
            created_at: thread.created_at,
            last_activity_at: thread.last_activity_at,
            turns: thread.turns.as_slice().to_vec(),
            inbox: thread.inbox,
            decisions: thread.decisions,
            items: thread.items.as_slice().to_vec(),
            requests: thread.requests.as_slice().to_vec(),
        }
    }
}

impl ThreadForm {
    /// The thread these records make, every record stamped as changed at
    /// `version`.
    fn into_thread(self, version: StreamVersion) -> Thread {
        let mut turns = self.turns;
        for turn in &mut turns {
            turn.open_items = self
                .items
                .iter()
                .filter(|i| i.turn == turn.id && i.status().is_open())
                .map(Item::id)
                .collect();
            turn.open_requests = self
                .requests
                .iter()
                .filter(|r| r.turn == turn.id && r.is_open())
                .map(Request::id)
                .collect();
        }
        let queue_head = turns
            .iter()
            .position(|t| t.state == TurnState::Queued)
            .unwrap_or(turns.len());
        let last_started = turns
            .iter()
            .rposition(|t| !matches!(t.state, TurnState::Queued | TurnState::Cancelled));
        Thread {
            id: self.id,
            project: self.project,
            title: self.title,
            profile: self.profile,
            model: self.model,
            permission_mode: self.permission_mode,
            tools: self.tools,
            origin: self.origin,
            ask_before: self.ask_before,
            opened_by: self.opened_by,
            role: self.role,
            native: self.native,
            archived: self.archived,
            created_at: self.created_at,
            last_activity_at: self.last_activity_at,
            turns: Indexed::from_records(turns, |t| t.id, version),
            queue_head,
            last_started,
            inbox: self.inbox,
            decisions: self.decisions,
            items: Indexed::from_records(self.items, |i| i.id, version),
            requests: Indexed::from_records(self.requests, |r| r.id, version),
        }
    }
}

/// A thread stream on the wire.
#[derive(Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "ThreadStream"))]
pub(super) struct ThreadStreamForm {
    id: ThreadId,
    /// The version of the last event folded in. The next event on the
    /// thread's stream has the version after it.
    version: StreamVersion,
    /// Absent until the thread is created.
    #[serde(default)]
    thread: Option<ThreadForm>,
}

impl From<ThreadStreamForm> for ThreadStream {
    fn from(form: ThreadStreamForm) -> Self {
        Self {
            id: form.id,
            version: form.version,
            thread: form.thread.map(|t| t.into_thread(form.version)),
        }
    }
}

impl ThreadStream {
    /// This stream with only its last `turns` turns and the items and
    /// requests of those turns. A turn that is not settled or cancelled is
    /// always kept, with every turn after it.
    ///
    /// Later events fold into the window as into the whole stream: only a
    /// turn that is not over takes events, and an event about a turn the
    /// window left out is ignored, as the whole stream ignores it.
    #[must_use]
    pub fn window(&self, turns: usize) -> Self {
        let Some(thread) = &self.thread else {
            return self.clone();
        };
        let all = thread.turns();
        let live = all
            .iter()
            .position(|t| !t.phase().is_terminal())
            .unwrap_or(all.len());
        let from = all.len().saturating_sub(turns).min(live);
        let kept = &all[from..];
        let ours = |turn| kept.iter().any(|t| t.id == turn);
        let mut form = ThreadForm::from(thread.clone_header());
        form.turns = kept.to_vec();
        form.inbox = thread
            .inbox()
            .iter()
            .filter(|e| {
                matches!(
                    thread.inbox_state(e),
                    super::InboxState::Pending | super::InboxState::InTurn
                ) || e.carried_by.is_some_and(ours)
            })
            .cloned()
            .collect();
        form.decisions = thread
            .decisions()
            .iter()
            .filter(|d| d.is_open())
            .cloned()
            .collect();
        form.items = thread
            .items()
            .iter()
            .filter(|i| ours(i.turn))
            .cloned()
            .collect();
        form.requests = thread
            .requests()
            .iter()
            .filter(|r| ours(r.turn))
            .cloned()
            .collect();
        Self {
            id: self.id,
            version: self.version,
            thread: Some(form.into_thread(self.version)),
        }
    }

    /// Replaces every command's output with an empty string and every
    /// tool's with null, and returns the items whose output it removed.
    pub fn strip_output_bodies(&mut self) -> Vec<ItemId> {
        let Some(thread) = &mut self.thread else {
            return Vec::new();
        };
        let ids: Vec<ItemId> = thread
            .items()
            .iter()
            .filter(|i| i.result().is_some())
            .map(Item::id)
            .collect();
        for id in &ids {
            if let Some(result) = thread
                .items
                .edit(*id, self.version)
                .and_then(|i| i.outcome.as_mut())
                .and_then(|o| o.result.as_mut())
            {
                result.clear_output();
            }
        }
        ids
    }
}

impl ItemResult {
    /// Leaves out the output body: a command's output becomes empty and a
    /// tool's null. The exit code and error flag stay.
    pub fn clear_output(&mut self) {
        match self {
            Self::Command { output, .. } => output.clear(),
            Self::Tool { output, .. } => *output = serde_json::Value::Null,
        }
    }
}

impl Thread {
    /// The thread without its records.
    fn clone_header(&self) -> Self {
        Self {
            id: self.id,
            project: self.project,
            title: self.title.clone(),
            profile: self.profile.clone(),
            model: self.model.clone(),
            permission_mode: self.permission_mode,
            tools: self.tools.clone(),
            origin: self.origin,
            ask_before: self.ask_before.clone(),
            opened_by: self.opened_by,
            role: self.role,
            native: self.native.clone(),
            archived: self.archived,
            created_at: self.created_at,
            last_activity_at: self.last_activity_at,
            turns: Indexed::new(),
            queue_head: 0,
            last_started: None,
            inbox: Vec::new(),
            decisions: Vec::new(),
            items: Indexed::new(),
            requests: Indexed::new(),
        }
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for ThreadStream {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        ThreadStreamForm::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        ThreadStreamForm::json_schema(generator)
    }
}
