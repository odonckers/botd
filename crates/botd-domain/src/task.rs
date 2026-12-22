//! Tasks: described chunks of work that a bot owns.
//!
//! A task lives on its bot's stream, so one writer decides all of a bot's
//! tasks and the rules that span them (a parent finishes after its
//! subtasks) are checked in one place. What a task's threads do stays on
//! their own streams.

use serde::{Deserialize, Serialize};

use crate::bot::HandedFrom;
use crate::hops::Hops;
use crate::id::{ProjectId, TaskId, ThreadId, Timestamp};
use crate::text::TextField;
use crate::thread::FirstTurn;
use crate::vocab::ThreadSpec;

/// The most worker threads a task may have.
pub const MAX_WORKERS: usize = 32;

/// How many levels below the bot's standing thread a worker may be: a worker
/// it starts is at level 1, one that worker starts at level 2.
pub const MAX_WORKER_DEPTH: usize = 3;

/// The most tasks one task may come after.
pub const MAX_LINKS: usize = 16;

/// What a task waits for from a task it comes after. Only a task that is
/// done lets it go.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OrderKind {
    /// The task, and every task below it, gets no worker and hands off no
    /// part of itself until the other task is done.
    #[default]
    StartAfter,
    /// The task is worked on beside the other task, and is reported done
    /// only once the other task is done.
    FinishAfter,
}

impl OrderKind {
    /// The kind's name, as the wire and the logs write it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::StartAfter => "start_after",
            Self::FinishAfter => "finish_after",
        }
    }
}

/// A task another one comes after, and what it waits for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TaskLink {
    pub task: TaskId,
    #[serde(default)]
    pub kind: OrderKind,
}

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

/// The kind of a [`TaskReport`], as an agent names it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    Status,
    Done,
    Failed,
}

impl TaskReport {
    /// The report of this kind that says `text`.
    pub fn of(kind: ReportKind, text: String) -> Self {
        match kind {
            ReportKind::Status => Self::Status { line: text },
            ReportKind::Done => Self::Done { summary: text },
            ReportKind::Failed => Self::Failed { reason: text },
        }
    }

    /// What the report says, and which text that is.
    pub fn text(&self) -> (TextField, &str) {
        match self {
            Self::Status { line } => (TextField::StatusLine, line),
            Self::Done { summary } => (TextField::Summary, summary),
            Self::Failed { reason } => (TextField::Reason, reason),
        }
    }

    /// How the task ends if this is the report that ends it. A status line
    /// ends nothing.
    pub fn outcome(&self) -> Option<TaskOutcome> {
        match self {
            Self::Status { .. } => None,
            Self::Done { summary } => Some(TaskOutcome::Done {
                summary: summary.clone(),
            }),
            Self::Failed { reason } => Some(TaskOutcome::Failed {
                reason: reason.clone(),
            }),
        }
    }
}

/// What a journal line is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum JournalKind {
    /// The bot reported progress.
    #[default]
    Status,
    /// The bot added what the person handed it, which is not progress.
    Note,
}

impl JournalKind {
    /// For `skip_serializing_if`: a status line is the default and is left
    /// out of the wire.
    pub const fn is_status(&self) -> bool {
        matches!(self, Self::Status)
    }
}

/// One line in a task's journal.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct JournalLine {
    pub at: Timestamp,
    pub kind: JournalKind,
    pub line: String,
}

/// A thread the bot started for a task, and what it was made as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Worker {
    pub thread: ThreadId,
    /// The thread that started it.
    pub parent: ThreadId,
    pub spec: ThreadSpec,
    /// The message the thread starts from, which making the thread needs. It
    /// is kept while the task is open and let go when the task ends: a
    /// worker of an ended task is never made, and the message is in the log.
    pub first: Option<FirstTurn>,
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
    /// The tasks this one comes after, and what it waits for from each.
    pub(crate) after: std::collections::BTreeMap<TaskId, OrderKind>,
    /// Where a task another bot handed over came from.
    pub(crate) handed_from: Option<HandedFrom>,
    pub(crate) peer_command: Option<crate::CommandId>,
    /// How many bot-to-bot steps led to the task, for one handed over.
    pub(crate) hops: Hops,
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
            after: std::collections::BTreeMap::new(),
            handed_from: None,
            peer_command: None,
            hops: Hops::ZERO,
            created_at: at,
            updated_at: at,
        }
    }

    /// Whether the task was filed as a part of `parent` with this title and
    /// brief, which is what asking again to file it must come to.
    pub(crate) fn filed_as(&self, parent: Option<TaskId>, title: &str, brief: &str) -> bool {
        self.parent == parent && self.title == title && self.brief == brief
    }

    /// Lets go of the messages the task's workers start from.
    pub(crate) fn release_workers(&mut self) {
        for worker in &mut self.workers {
            worker.first = None;
        }
    }

    /// Where the task came from, when another bot handed it over.
    pub const fn handed_from(&self) -> Option<&HandedFrom> {
        self.handed_from.as_ref()
    }

    /// The local submission command for a task requiring peer authorization.
    pub const fn peer_command(&self) -> Option<crate::CommandId> {
        self.peer_command
    }

    /// How many bot-to-bot steps led to the task.
    pub const fn hops(&self) -> Hops {
        self.hops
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

    /// The tasks this one comes after, in id order, with what it waits for
    /// from each. [`Bot::waiting_on`](crate::Bot::waiting_on) says which of
    /// them still hold it back.
    pub fn after(&self) -> impl Iterator<Item = TaskLink> + '_ {
        self.after.iter().map(|(task, kind)| TaskLink {
            task: *task,
            kind: *kind,
        })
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

    /// The latest line of progress the bot reported, while the task is open.
    /// A note is not progress.
    pub fn doing(&self) -> Option<&str> {
        self.phase
            .is_open()
            .then(|| {
                self.journal
                    .iter()
                    .rev()
                    .find(|l| l.kind == JournalKind::Status)
                    .map(|l| l.line.as_str())
            })
            .flatten()
    }
}
