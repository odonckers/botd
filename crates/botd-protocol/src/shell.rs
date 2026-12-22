//! The shell subscription: projects, thread summaries and the decision
//! queue, and how its changes fold.

pub use botd_domain::JournalKind;
use botd_domain::{
    BotId, DecisionId, DecisionKind, ModelSelection, PermissionMode, ProfileId, ProjectId,
    RequestDetails, RequestId, TaskId, TaskLink, TaskPhase, ThreadId, ThreadOrigin, Timestamp,
    Tools, TurnId,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Everything the shell subscription shows, at a sequence.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct ShellSnapshot {
    /// Projects that are not removed, by id.
    pub projects: Vec<ProjectSummary>,
    /// Every thread, archived ones included, by id.
    pub threads: Vec<ThreadSummary>,
    /// Every open harness request, oldest first.
    pub decisions: Vec<Decision>,
    /// Every open decision an agent raised and every open attention item
    /// botd raised, oldest first. With `decisions` it is the decision queue.
    #[serde(default)]
    pub agent_decisions: Vec<AgentDecision>,
    /// Every configured bot, by id.
    #[serde(default)]
    pub bots: Vec<BotSummary>,
    /// Every task, finished ones included, by id.
    #[serde(default)]
    pub tasks: Vec<TaskSummary>,
}

/// A project as the shell shows it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProjectSummary {
    pub id: ProjectId,
    pub title: String,
    /// The project folder, as a path on the server's machine.
    pub root: String,
    pub created_at: Timestamp,
}

/// A bot as the shell shows it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct BotSummary {
    pub id: BotId,
    /// The name its file has, such as `chief`.
    pub name: String,
    /// What its file says the bot is for. Empty when it says nothing.
    #[serde(default)]
    pub description: String,
    /// The bot's one current standing thread. Absent until the server has
    /// made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing_thread: Option<ThreadId>,
}

/// A task as the shell shows it. The server derives it from the bot's
/// events and the events of the task's threads; no command writes it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct TaskSummary {
    /// Journal entries, including repeated lines with the same timestamp.
    /// Zero is also the fallback for older senders.
    #[serde(default)]
    pub journal_len: usize,
    pub id: TaskId,
    /// The bot that owns the task.
    pub bot: BotId,
    pub title: String,
    pub phase: TaskPhase,
    /// The latest line the bot reported while the task is open. Absent
    /// before the first and once the task is finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// The task this one is a subtask of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TaskId>,
    /// The project the task's worker threads run in. Absent when the task
    /// has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectId>,
    /// The tasks this one comes after, and what it waits for from each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<TaskLink>,
    /// The links that still hold the task back: its own to tasks that are
    /// not done, and the `start_after` links of the tasks above it. Empty
    /// once the task has ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting_on: Vec<TaskLink>,
    /// The sum of `open_decisions` over the task's threads.
    pub open_decisions: u32,
    /// Whether anything of the task waits on the user.
    pub needs_user: bool,
    /// The threads whose `task` this is, in the order they were created.
    pub threads: Vec<ThreadId>,
    pub created_at: Timestamp,
    /// The time of the task's latest event or of the latest event of one of
    /// its threads, to the millisecond. A thread's event that changes nothing
    /// else of the summary is not sent as a change.
    pub updated_at: Timestamp,
}

/// How a task ended, as `read_task` tells it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum TaskResult {
    /// The bot reported it done.
    Done { summary: String },
    /// The bot reported it failed, or the bot was removed.
    Failed { reason: String },
    /// A client cancelled it, or the task it is a part of ended.
    Cancelled,
}

/// A line the bot reported or noted on a task.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct JournalEntry {
    pub at: Timestamp,
    /// Absent for a status line.
    #[serde(default, skip_serializing_if = "JournalKind::is_status")]
    pub kind: JournalKind,
    pub line: String,
}

/// One task in full, as `read_task` answers.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct TaskDetail {
    pub summary: TaskSummary,
    /// The prompt the task was filed with.
    pub brief: String,
    /// Each status line the bot reported, oldest first.
    pub journal: Vec<JournalEntry>,
    /// How the task ended. Absent while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TaskResult>,
    /// The ids of the task's direct subtasks.
    pub subtasks: Vec<TaskId>,
    /// The ids of the tasks that come after this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<TaskId>,
}

/// A thread as the shell shows it, without its transcript.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ThreadSummary {
    pub id: ThreadId,
    pub project: ProjectId,
    pub title: String,
    pub profile: ProfileId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
    /// The kinds of tool the agent may use.
    pub tools: Tools,
    /// How the thread was started: `session` or `ask`.
    pub origin: ThreadOrigin,
    /// The bot the thread belongs to. Absent for a plain session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<BotId>,
    /// The task a worker thread serves. Absent for a session and for a
    /// bot's standing thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    /// The thread that started this one, for a worker thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ThreadId>,
    pub status: ThreadStatus,
    pub archived: bool,
    /// Turns that ever started or are queued, cancelled ones excluded.
    pub turns: u32,
    /// Turns waiting for the one in flight.
    pub queued_turns: u32,
    /// Harness requests, decisions and attention items of this thread
    /// waiting on the user.
    pub open_decisions: u32,
    pub created_at: Timestamp,
    pub last_activity_at: Timestamp,
}

/// What a thread is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    /// No turn in flight.
    Idle,
    /// A turn is starting, running or finishing.
    Running,
    /// A turn waits on the user's answer to a decision.
    Waiting,
    /// A status this build does not know, from a newer server.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// One item of the decision queue: a harness request waiting on the user.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Decision {
    /// Answered with the thread's `answer_request` command.
    pub request: RequestId,
    pub thread: ThreadId,
    pub project: ProjectId,
    pub turn: TurnId,
    pub details: RequestDetails,
    /// The task it waits for: the one a worker thread serves, or the one the
    /// standing thread was working when it asked. Absent when it belongs to
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    /// When the request opened. A server that does not say leaves the time
    /// zero, which sorts it first.
    #[serde(default)]
    pub raised_at: Timestamp,
}

/// One item of the decision queue that is not a harness request: a decision
/// an agent raised with its `raise_decision` tool, or an attention item botd
/// raised to say something needs the person.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AgentDecision {
    /// Answered with the thread's `answer_decision` command, on `thread`.
    pub decision: DecisionId,
    /// The thread that raised it.
    pub thread: ThreadId,
    pub project: ProjectId,
    /// The task it is about. Absent when it belongs to none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
    pub kind: DecisionKind,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    pub raised_at: Timestamp,
}

/// The shell changes one log event caused, in order.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ShellEvent {
    pub changes: Vec<ShellChange>,
}

/// One change to the shell.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShellChange {
    /// A project was created or changed. Replaces any summary with its id.
    ProjectUpserted {
        project: ProjectSummary,
    },
    ProjectRemoved {
        project: ProjectId,
    },
    /// A thread was created or changed. Replaces any summary with its id.
    ThreadUpserted {
        thread: ThreadSummary,
    },
    /// A bot was configured or changed. Replaces any entry with its id.
    BotUpserted {
        bot: BotSummary,
    },
    /// A bot's file is gone. Its threads stay.
    BotRemoved {
        bot: BotId,
    },
    /// A task was filed or changed. Replaces any summary with its id.
    TaskUpserted {
        task: TaskSummary,
    },
    /// A task was archived. No server sends this yet; a client folds it.
    TaskRemoved {
        task: TaskId,
    },
    /// A decision entered the queue. It joins the end.
    DecisionOpened {
        decision: Decision,
    },
    /// A decision left the queue: answered, withdrawn or expired.
    DecisionClosed {
        request: RequestId,
    },
    /// A decision an agent raised, or an attention item, entered the queue.
    /// It joins the end.
    AgentDecisionOpened {
        decision: AgentDecision,
    },
    /// A decision of an agent, or an attention item, left the queue:
    /// answered, withdrawn or its cause gone.
    AgentDecisionClosed {
        decision: DecisionId,
    },
    /// A change this build does not know, from a newer server. Folding it
    /// changes nothing.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

impl ShellSnapshot {
    /// Folds one change. Every client folds the same changes the same way.
    pub fn apply(&mut self, change: &ShellChange) {
        match change {
            ShellChange::ProjectUpserted { project } => {
                upsert(&mut self.projects, project.clone(), |p| p.id);
            }
            ShellChange::ProjectRemoved { project } => self.projects.retain(|p| p.id != *project),
            ShellChange::ThreadUpserted { thread } => {
                upsert(&mut self.threads, thread.clone(), |t| t.id);
            }
            ShellChange::BotUpserted { bot } => upsert(&mut self.bots, bot.clone(), |b| b.id),
            ShellChange::BotRemoved { bot } => self.bots.retain(|b| b.id != *bot),
            ShellChange::TaskUpserted { task } => upsert(&mut self.tasks, task.clone(), |t| t.id),
            ShellChange::TaskRemoved { task } => self.tasks.retain(|t| t.id != *task),
            ShellChange::DecisionOpened { decision } => {
                self.decisions.retain(|d| d.request != decision.request);
                self.decisions.push(decision.clone());
            }
            ShellChange::DecisionClosed { request } => {
                self.decisions.retain(|d| d.request != *request);
            }
            ShellChange::AgentDecisionOpened { decision } => {
                self.agent_decisions
                    .retain(|d| d.decision != decision.decision);
                self.agent_decisions.push(decision.clone());
            }
            ShellChange::AgentDecisionClosed { decision } => {
                self.agent_decisions.retain(|d| d.decision != *decision);
            }
            ShellChange::Unknown => {}
        }
    }

    pub fn project(&self, id: ProjectId) -> Option<&ProjectSummary> {
        self.projects.iter().find(|p| p.id == id)
    }

    pub fn thread(&self, id: ThreadId) -> Option<&ThreadSummary> {
        self.threads.iter().find(|t| t.id == id)
    }

    pub fn bot(&self, id: BotId) -> Option<&BotSummary> {
        self.bots.iter().find(|b| b.id == id)
    }

    pub fn task(&self, id: TaskId) -> Option<&TaskSummary> {
        self.tasks.iter().find(|t| t.id == id)
    }

    /// The bot a thread belongs to, if it belongs to one.
    pub fn bot_of(&self, thread: ThreadId) -> Option<&BotSummary> {
        self.bot(self.thread(thread)?.bot?)
    }
}

/// Replaces the row with `row`'s key, or inserts it in key order.
fn upsert<T, K: Ord>(rows: &mut Vec<T>, row: T, key: impl Fn(&T) -> K) {
    match rows.binary_search_by(|r| key(r).cmp(&key(&row))) {
        Ok(at) => rows[at] = row,
        Err(at) => rows.insert(at, row),
    }
}
