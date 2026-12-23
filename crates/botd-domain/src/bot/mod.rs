//! The bot stream: a bot, its name, its one standing thread and its tasks.
//!
//! What a bot is (its instructions, its soul, its model) lives in its file
//! and is not an event. The stream keeps what the file cannot: the bot's
//! identity across renames, the standing thread the person talks to it in,
//! and the tasks it was handed with the threads it started for them.

mod captures;
mod handoff;
mod order;
mod tasks;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::hops::Hops;
use crate::id::{BotId, InboxId, ProfileId, ProjectId, StreamVersion, TaskId, ThreadId, Timestamp};
use crate::ignored::Ignored;
use crate::memory::BotName;
use crate::rejection::Rejection;
use crate::task::{OrderKind, Task, TaskLink, TaskOutcome, TaskPhase, TaskReport, Worker};
use crate::thread::FirstTurn;
use crate::vocab::ThreadSpec;

pub use captures::{Capture, FileAs, Filed};
pub use handoff::{HandOffSpec, Handed, HandedFrom};

/// What the engine records on a bot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotEngineCommand {
    /// The bot's file declares this name and description, and a standing
    /// thread made as `spec` says. The first declaration registers the bot,
    /// a different name renames it, one for a removed bot brings it back,
    /// and one whose profile is not the standing thread's opens
    /// a new standing thread, as `standing`, in place of the old.
    ///
    /// The caller mints `standing`. It becomes the thread's id only when
    /// the declaration needs a new thread; otherwise it is not used.
    Declare {
        name: BotName,
        description: String,
        standing: ThreadId,
        spec: ThreadSpec,
    },
    /// The bot's file is gone. Its open tasks fail.
    Remove,
    /// Files a task for the bot. The caller mints `task`, so asking again
    /// files no second task.
    SubmitTask {
        task: TaskId,
        title: String,
        brief: String,
        project: Option<ProjectId>,
        /// The tasks the new task comes after.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after: Vec<TaskLink>,
    },
    /// The bot's standing thread started reading the task. A task that is no
    /// longer queued is left as it is.
    StartTask { task: TaskId },
    /// The bot reports on a task.
    ReportTask { task: TaskId, report: TaskReport },
    /// The bot splits `parent` and files a part of it, which it starts on.
    CreateSubtask {
        task: TaskId,
        parent: TaskId,
        title: String,
        brief: String,
        /// The tasks the subtask comes after.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after: Vec<TaskLink>,
    },
    /// Makes `task` come after `after`, or changes what it waits for.
    OrderTask {
        task: TaskId,
        after: TaskId,
        kind: OrderKind,
    },
    /// Takes away the link that makes `task` come after `after`.
    UnorderTask { task: TaskId, after: TaskId },
    /// The bot starts the thread `thread` for `task`, to be made as `spec`
    /// says and to start from `first`. The caller mints every id.
    StartWorker {
        task: TaskId,
        thread: ThreadId,
        parent: ThreadId,
        spec: ThreadSpec,
        first: FirstTurn,
    },
    /// The person hands the bot a thought. The caller mints `capture`, so
    /// handing it over again stores no second one.
    StoreCapture {
        capture: InboxId,
        text: String,
        project: Option<ProjectId>,
    },
    /// The bot files a capture it read: as a note on a task, a subtask or a
    /// task. Filing a capture the same way again holds.
    FileCapture { capture: InboxId, filing: FileAs },
    /// The bot hands a task to the bot `to`. The caller mints `handed`, so
    /// asking again hands over no second task. `task` is the bot's own task
    /// it is part of, which is not done until this one ends.
    HandOffTask {
        handed: TaskId,
        #[serde(flatten)]
        spec: HandOffSpec,
    },
    /// The bot receives a task another bot handed it. The id is the one
    /// the other bot minted.
    ReceiveTask {
        task: TaskId,
        #[serde(rename = "origin")]
        handed_from: HandedFrom,
        title: String,
        brief: String,
        #[serde(default, skip_serializing_if = "Hops::is_zero")]
        hops: Hops,
    },
    /// The bot that took a task it handed off says how it ended.
    EndHandedOff { handed: TaskId, outcome: String },
}

/// What a client asks of a bot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum BotCommand {
    /// Cancels a task and every open task under it.
    CancelTask { task: TaskId },
    /// Makes `task` come after `after`, or, with `remove`, takes the link
    /// away.
    OrderTask {
        task: TaskId,
        after: TaskId,
        #[serde(default)]
        kind: OrderKind,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remove: bool,
    },
}

/// What happened to a bot. Stored forever.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotEvent {
    BotRegistered {
        name: BotName,
    },
    BotRenamed {
        name: BotName,
    },
    /// The bot's file says this about it now.
    BotDescribed {
        description: String,
    },
    /// The bot's file came back after it was removed.
    BotRevived,
    BotRemoved,
    /// `thread` is now the bot's standing thread, to be made as `spec` says.
    /// It replaces the bot's last one, which is to be archived.
    StandingThreadOpened {
        thread: ThreadId,
        #[serde(flatten)]
        spec: ThreadSpec,
    },
    /// A task was filed, and waits for the bot's standing thread to read it.
    TaskSubmitted {
        task: TaskId,
        title: String,
        brief: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectId>,
    },
    /// The bot's standing thread started reading the task.
    TaskStarted {
        task: TaskId,
    },
    /// The bot reported a line of progress.
    TaskReported {
        task: TaskId,
        line: String,
    },
    /// The bot reported the task done or failed.
    TaskFinished {
        task: TaskId,
        outcome: TaskOutcome,
    },
    /// The task was cancelled: by a client, or because a task above it
    /// failed or was cancelled.
    TaskCancelled {
        task: TaskId,
    },
    /// The bot filed a part of `parent`. It starts working at once, in the
    /// project its parent has.
    SubtaskCreated {
        task: TaskId,
        parent: TaskId,
        title: String,
        brief: String,
    },
    /// `task` comes after `after` now, and waits for it as `kind` says.
    TaskOrdered {
        task: TaskId,
        after: TaskId,
        kind: OrderKind,
    },
    /// `task` no longer comes after `after`.
    TaskUnordered {
        task: TaskId,
        after: TaskId,
    },
    /// The bot started `thread` for `task`, to be made as `spec` says.
    WorkerStarted {
        task: TaskId,
        thread: ThreadId,
        parent: ThreadId,
        #[serde(flatten)]
        spec: ThreadSpec,
        first: FirstTurn,
    },
    /// The bot handed a task to another bot.
    TaskHandedOff {
        handed: TaskId,
        #[serde(flatten)]
        spec: HandOffSpec,
    },
    /// Another bot handed the bot a task, which waits for the standing
    /// thread to read it.
    TaskReceived {
        task: TaskId,
        #[serde(rename = "origin")]
        handed_from: HandedFrom,
        title: String,
        brief: String,
        #[serde(default, skip_serializing_if = "Hops::is_zero")]
        hops: Hops,
    },
    /// The bot that took the task it handed off ended it, and says how.
    HandedOffEnded {
        handed: TaskId,
        outcome: String,
    },
    /// The person handed the bot a thought, which waits for the bot to file.
    CaptureStored {
        capture: InboxId,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectId>,
    },
    /// The bot filed the capture.
    CaptureFiled {
        capture: InboxId,
        #[serde(flatten)]
        filed: Filed,
    },
    /// The bot added a note to the task's journal, from a capture.
    TaskNoted {
        task: TaskId,
        note: String,
    },
    /// The bot made a task of its own from a capture. It starts working at
    /// once, in the project the capture named.
    TaskCreated {
        task: TaskId,
        title: String,
        brief: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectId>,
    },
}

/// A bot's standing thread and what it was made as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Standing {
    pub thread: ThreadId,
    pub spec: ThreadSpec,
}

impl Standing {
    /// The profile the thread runs on.
    pub const fn profile(&self) -> &ProfileId {
        &self.spec.profile
    }
}

/// Read model of one bot.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Bot {
    id: BotId,
    name: BotName,
    description: String,
    standing: Option<Standing>,
    removed: bool,
    tasks: BTreeMap<TaskId, Task>,
    handed: BTreeMap<TaskId, Handed>,
    captures: BTreeMap<InboxId, Capture>,
    created_at: Timestamp,
}

impl Bot {
    pub const fn id(&self) -> BotId {
        self.id
    }

    pub const fn name(&self) -> &BotName {
        &self.name
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub const fn standing(&self) -> Option<&Standing> {
        self.standing.as_ref()
    }

    pub const fn is_removed(&self) -> bool {
        self.removed
    }

    /// Whether `thread` is the bot's current standing thread, the one that
    /// reads what the bot is handed.
    pub fn is_standing(&self, thread: ThreadId) -> bool {
        self.standing.as_ref().is_some_and(|s| s.thread == thread)
    }

    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    /// Every task, finished ones included.
    pub const fn tasks(&self) -> &BTreeMap<TaskId, Task> {
        &self.tasks
    }

    pub fn task(&self, id: TaskId) -> Option<&Task> {
        self.tasks.get(&id)
    }

    /// A task available to ordinary local operations.
    pub fn local_task(&self, id: TaskId) -> Option<&Task> {
        self.task(id).filter(|task| task.peer_command.is_none())
    }

    /// Open tasks available to the ordinary local execution path.
    pub fn open_tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks
            .values()
            .filter(|t| t.phase.is_open() && t.peer_command.is_none())
    }

    /// The task a worker thread was started for, and the worker.
    pub fn worker(&self, thread: ThreadId) -> Option<(&Task, &Worker)> {
        self.tasks
            .values()
            .filter(|task| task.peer_command.is_none())
            .find_map(|task| {
                task.workers
                    .iter()
                    .find(|w| w.thread == thread)
                    .map(|w| (task, w))
            })
    }
}

/// The events that make `bot` as its file declares it.
fn declare(
    bot: Option<&Bot>,
    name: &BotName,
    description: &str,
    standing: ThreadId,
    spec: &ThreadSpec,
) -> Vec<BotEvent> {
    let mut events = Vec::new();
    match bot {
        None => events.push(BotEvent::BotRegistered { name: name.clone() }),
        Some(bot) => {
            if bot.removed {
                events.push(BotEvent::BotRevived);
            }
            if &bot.name != name {
                events.push(BotEvent::BotRenamed { name: name.clone() });
            }
        }
    }
    if bot.map_or("", Bot::description) != description {
        events.push(BotEvent::BotDescribed {
            description: description.to_owned(),
        });
    }
    let current = bot.and_then(|b| b.standing.as_ref());
    if current.is_none_or(|s| s.profile() != &spec.profile) {
        events.push(BotEvent::StandingThreadOpened {
            thread: standing,
            spec: spec.clone(),
        });
    }
    events
}

/// The state of one bot stream: what `decide` reads and `apply` folds into.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BotStream {
    id: BotId,
    version: StreamVersion,
    bot: Option<Bot>,
}

impl BotStream {
    pub const fn new(id: BotId) -> Self {
        Self {
            id,
            version: StreamVersion(0),
            bot: None,
        }
    }

    pub const fn id(&self) -> BotId {
        self.id
    }

    /// The version `decide` ran against, which the store checks at commit.
    pub const fn version(&self) -> StreamVersion {
        self.version
    }

    pub const fn bot(&self) -> Option<&Bot> {
        self.bot.as_ref()
    }

    /// Bind a private receipt after folding its task submission. The command
    /// identifies the source record and conveys no permission to run the task.
    pub fn bind_peer_task(
        &mut self,
        task: TaskId,
        command: crate::CommandId,
        hops: Hops,
    ) -> Result<(), Ignored> {
        let found = self
            .bot
            .as_mut()
            .and_then(|b| b.tasks.get_mut(&task))
            .ok_or(Ignored::TaskNotFound(task))?;
        if found.peer_command.is_some()
            || found.handed_from.is_some()
            || found.parent.is_some()
            || found.project.is_some()
            || found.phase != TaskPhase::Queued
            || hops.is_zero()
            || command.as_uuid().is_nil()
        {
            return Err(Ignored::TaskNotOpen(task));
        }
        found.peer_command = Some(command);
        found.hops = hops;
        Ok(())
    }

    /// Decides the events for a fact the engine records. A fact that already
    /// holds decides to no events.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per command, read top to bottom"
    )]
    pub fn decide(&self, command: &BotEngineCommand) -> Result<Vec<BotEvent>, Rejection> {
        match (command, &self.bot) {
            (
                BotEngineCommand::Declare {
                    name,
                    description,
                    standing,
                    spec,
                },
                bot,
            ) => Ok(declare(bot.as_ref(), name, description, *standing, spec)),
            (_, None) => Err(Rejection::NotCreated),
            (BotEngineCommand::Remove, Some(bot)) if bot.removed => Ok(vec![]),
            (BotEngineCommand::Remove, Some(bot)) => {
                let mut events = Vec::new();
                let roots = bot
                    .tasks
                    .values()
                    .filter(|t| t.phase.is_open() && t.parent.is_none());
                for root in roots {
                    events.extend(bot.close(
                        root.id,
                        BotEvent::TaskFinished {
                            task: root.id,
                            outcome: TaskOutcome::Failed {
                                reason: "the bot was removed".to_owned(),
                            },
                        },
                    ));
                }
                events.push(BotEvent::BotRemoved);
                Ok(events)
            }
            (
                BotEngineCommand::SubmitTask {
                    task,
                    title,
                    brief,
                    project,
                    after,
                },
                Some(bot),
            ) => bot.submit(*task, title, brief, *project, after),
            (BotEngineCommand::StartTask { task }, Some(bot)) => {
                Ok(if bot.known_task(*task)?.phase == TaskPhase::Queued {
                    vec![BotEvent::TaskStarted { task: *task }]
                } else {
                    vec![]
                })
            }
            (BotEngineCommand::ReportTask { task, report }, Some(bot)) => bot.report(*task, report),
            (
                BotEngineCommand::CreateSubtask {
                    task,
                    parent,
                    title,
                    brief,
                    after,
                },
                Some(bot),
            ) => bot.subtask(*task, *parent, title, brief, after),
            (BotEngineCommand::OrderTask { task, after, kind }, Some(bot)) => {
                bot.order(*task, *after, Some(*kind))
            }
            (BotEngineCommand::UnorderTask { task, after }, Some(bot)) => {
                bot.order(*task, *after, None)
            }
            (
                BotEngineCommand::StartWorker {
                    task,
                    thread,
                    parent,
                    spec,
                    first,
                },
                Some(bot),
            ) => bot.start_worker(*task, *thread, *parent, spec, first),
            (
                BotEngineCommand::StoreCapture {
                    capture,
                    text,
                    project,
                },
                Some(bot),
            ) => bot.store_capture(*capture, text, *project),
            (BotEngineCommand::FileCapture { capture, filing }, Some(bot)) => {
                bot.file_capture(*capture, filing)
            }
            (BotEngineCommand::HandOffTask { handed, spec }, Some(bot)) => {
                bot.hand_off(*handed, spec)
            }
            (
                BotEngineCommand::ReceiveTask {
                    task,
                    handed_from,
                    title,
                    brief,
                    hops,
                },
                Some(bot),
            ) => bot.receive(*task, handed_from, title, brief, *hops),
            (BotEngineCommand::EndHandedOff { handed, outcome }, Some(bot)) => {
                bot.end_handed(*handed, outcome)
            }
        }
    }

    /// Decides the events for what a client asks of the bot.
    pub fn decide_client(&self, command: &BotCommand) -> Result<Vec<BotEvent>, Rejection> {
        let bot = self.bot.as_ref().ok_or(Rejection::NotCreated)?;
        match command {
            BotCommand::CancelTask { task } => {
                let found = bot.known_task(*task)?;
                match found.phase {
                    TaskPhase::Cancelled => Ok(vec![]),
                    TaskPhase::Done | TaskPhase::Failed => Err(Rejection::TaskNotOpen {
                        task: *task,
                        phase: found.phase,
                    }),
                    TaskPhase::Queued | TaskPhase::Working => Ok(bot.cancel(*task)),
                }
            }
            BotCommand::OrderTask {
                task,
                after,
                kind,
                remove,
            } => bot.order(*task, *after, (!remove).then_some(*kind)),
        }
    }

    /// Folds one event recorded at `at`. Like
    /// [`ProjectStream::apply`](crate::ProjectStream::apply), the version
    /// always advances and an event that does not fit changes nothing else.
    pub fn apply(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        self.version = self.version.next();
        match (event, &mut self.bot) {
            (BotEvent::BotRegistered { name }, slot @ None) => {
                *slot = Some(Bot {
                    id: self.id,
                    name: name.clone(),
                    description: String::new(),
                    standing: None,
                    removed: false,
                    tasks: BTreeMap::new(),
                    handed: BTreeMap::new(),
                    captures: BTreeMap::new(),
                    created_at: at,
                });
            }
            (BotEvent::BotRegistered { .. }, Some(_)) => return Err(Ignored::AlreadyCreated),
            (_, None) => return Err(Ignored::NotCreated),
            (BotEvent::BotRenamed { name }, Some(bot)) => bot.name.clone_from(name),
            (BotEvent::BotDescribed { description }, Some(bot)) => {
                bot.description.clone_from(description);
            }
            (BotEvent::BotRevived, Some(bot)) => bot.removed = false,
            (BotEvent::BotRemoved, Some(bot)) => bot.removed = true,
            (BotEvent::StandingThreadOpened { thread, spec }, Some(bot)) => {
                bot.standing = Some(Standing {
                    thread: *thread,
                    spec: spec.clone(),
                });
            }
            (
                event @ (BotEvent::CaptureStored { .. } | BotEvent::CaptureFiled { .. }),
                Some(bot),
            ) => {
                bot.apply_capture(event, at)?;
            }
            (
                event @ (BotEvent::TaskHandedOff { .. }
                | BotEvent::TaskReceived { .. }
                | BotEvent::HandedOffEnded { .. }),
                Some(bot),
            ) => bot.apply_handoff(event, at)?,
            (
                event @ (BotEvent::TaskSubmitted { .. }
                | BotEvent::TaskCreated { .. }
                | BotEvent::SubtaskCreated { .. }
                | BotEvent::TaskStarted { .. }
                | BotEvent::TaskReported { .. }
                | BotEvent::TaskNoted { .. }
                | BotEvent::TaskFinished { .. }
                | BotEvent::TaskCancelled { .. }
                | BotEvent::WorkerStarted { .. }),
                Some(bot),
            ) => bot.apply_task(event, at)?,
            (
                event @ (BotEvent::TaskOrdered { .. } | BotEvent::TaskUnordered { .. }),
                Some(bot),
            ) => bot.apply_order(event, at)?,
        }
        Ok(())
    }
}
