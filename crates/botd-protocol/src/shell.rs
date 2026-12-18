//! The shell subscription: projects, thread summaries and the decision
//! queue, and how its changes fold.

use botd_domain::{
    BotId, ModelSelection, PermissionMode, ProjectId, ProviderInstanceId, RequestDetails,
    RequestId, ThreadId, ThreadOrigin, Timestamp, Tools, TurnId,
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
    /// Every open decision, oldest first.
    pub decisions: Vec<Decision>,
    /// Every configured bot, by id.
    #[serde(default)]
    pub bots: Vec<BotSummary>,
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

/// A thread as the shell shows it, without its transcript.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ThreadSummary {
    pub id: ThreadId,
    pub project: ProjectId,
    pub title: String,
    pub provider: ProviderInstanceId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
    /// The kinds of tool the agent may use.
    pub tools: Tools,
    /// How the thread was started: `session` or `ask`.
    pub origin: ThreadOrigin,
    /// The bot the thread belongs to. Absent for a plain session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<BotId>,
    pub status: ThreadStatus,
    pub archived: bool,
    /// Turns that ever started or are queued, cancelled ones excluded.
    pub turns: u32,
    /// Turns waiting for the one in flight.
    pub queued_turns: u32,
    /// Requests of this thread waiting on the user.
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

/// One item of the decision queue: a provider request waiting on the user.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Decision {
    /// Answered with the thread's `answer_request` command.
    pub request: RequestId,
    pub thread: ThreadId,
    pub project: ProjectId,
    pub turn: TurnId,
    pub details: RequestDetails,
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
    /// A decision entered the queue. It joins the end.
    DecisionOpened {
        decision: Decision,
    },
    /// A decision left the queue: answered, withdrawn or expired.
    DecisionClosed {
        request: RequestId,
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
            ShellChange::DecisionOpened { decision } => {
                self.decisions.retain(|d| d.request != decision.request);
                self.decisions.push(decision.clone());
            }
            ShellChange::DecisionClosed { request } => {
                self.decisions.retain(|d| d.request != *request);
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
