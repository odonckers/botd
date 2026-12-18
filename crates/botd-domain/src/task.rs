//! Tasks: described chunks of work that a bot owns.
//!
//! A task lives on its bot's stream, so one writer decides all of a bot's
//! tasks and the rules that span them (a parent finishes after its
//! subtasks) are checked in one place. What a task's threads do stays on
//! their own streams.

use serde::{Deserialize, Serialize};

use crate::id::{ProjectId, TaskId, ThreadId, Timestamp};
use crate::thread::FirstTurn;
use crate::vocab::ThreadSpec;

/// Where a task is in its life.
///
/// ```text
/// queued --the bot reads it--> working --reported done--> done
/// queued | working --reported failed, or the bot is removed--> failed
/// queued | working --cancelled, or a parent failed or was cancelled--> cancelled
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TaskPhase {
    /// Filed, and waiting for the bot to read it.
    Queued,
    Working,
    Done,
    Failed,
    Cancelled,
}

impl TaskPhase {
    /// The phase's name, as the wire and the logs write it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Working => "working",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// The task can still change: it is queued or being worked on.
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Queued | Self::Working)
    }
}

impl std::fmt::Display for TaskPhase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// How a task ended, when it ended by the bot's report.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum TaskOutcome {
    Done { summary: String },
    Failed { reason: String },
}

/// What the bot reports on a task.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TaskReport {
    /// A line of progress, kept in the task's journal.
    Status {
        line: String,
    },
    Done {
        summary: String,
    },
    Failed {
        reason: String,
    },
}

/// One line the bot reported on a task.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct JournalLine {
    pub at: Timestamp,
    pub line: String,
}

/// A thread the bot started for a task, and what it was made as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Worker {
    pub thread: ThreadId,
    /// The thread that started it.
    pub parent: ThreadId,
    pub spec: ThreadSpec,
    pub first: FirstTurn,
}

/// Read model of one task.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Task {
    pub(crate) id: TaskId,
    pub(crate) parent: Option<TaskId>,
    pub(crate) title: String,
    pub(crate) brief: String,
    pub(crate) project: Option<ProjectId>,
    pub(crate) phase: TaskPhase,
    pub(crate) journal: Vec<JournalLine>,
    pub(crate) outcome: Option<TaskOutcome>,
    pub(crate) workers: Vec<Worker>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

impl Task {
    pub(crate) fn new(
        id: TaskId,
        parent: Option<TaskId>,
        title: &str,
        brief: &str,
        project: Option<ProjectId>,
        phase: TaskPhase,
        at: Timestamp,
    ) -> Self {
        Self {
            id,
            parent,
            title: title.to_owned(),
            brief: brief.to_owned(),
            project,
            phase,
            journal: Vec::new(),
            outcome: None,
            workers: Vec::new(),
            created_at: at,
            updated_at: at,
        }
    }

    pub const fn id(&self) -> TaskId {
        self.id
    }

    /// The task this one is a part of.
    pub const fn parent(&self) -> Option<TaskId> {
        self.parent
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// What the task is, in the words it was handed over in.
    pub fn brief(&self) -> &str {
        &self.brief
    }

    /// The project the task's worker threads run in.
    pub const fn project(&self) -> Option<ProjectId> {
        self.project
    }

    pub const fn phase(&self) -> TaskPhase {
        self.phase
    }

    /// The lines the bot reported, oldest first.
    pub fn journal(&self) -> &[JournalLine] {
        &self.journal
    }

    /// How the task ended, once the bot reported it done or failed.
    pub const fn outcome(&self) -> Option<&TaskOutcome> {
        self.outcome.as_ref()
    }

    /// The threads started for the task, in the order they were.
    pub fn workers(&self) -> &[Worker] {
        &self.workers
    }

    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// When the last event that changed the task was recorded.
    pub const fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    /// The latest line the bot reported, while the task is open.
    pub fn doing(&self) -> Option<&str> {
        self.phase
            .is_open()
            .then(|| self.journal.last().map(|l| l.line.as_str()))
            .flatten()
    }
}
