//! The bot stream: a bot, its name, its one standing thread and its tasks.
//!
//! What a bot is (its instructions, its soul, its model) lives in its file
//! and is not an event. The stream keeps what the file cannot: the bot's
//! identity across renames, the standing thread the person talks to it in,
//! and the tasks it was handed with the threads it started for them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::id::{BotId, ProjectId, ProviderInstanceId, StreamVersion, TaskId, ThreadId, Timestamp};
use crate::ignored::Ignored;
use crate::memory::BotName;
use crate::rejection::Rejection;
use crate::task::{JournalLine, Task, TaskOutcome, TaskPhase, TaskReport, Worker};
use crate::thread::FirstTurn;
use crate::vocab::ThreadSpec;

/// What the engine records on a bot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BotEngineCommand {
    /// The bot's file declares this name and description, and a standing
    /// thread made as `spec` says. The first declaration registers the bot,
    /// a different name renames it, one for a removed bot brings it back,
    /// and one whose provider instance is not the standing thread's opens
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
    },
    /// The bot starts the thread `thread` for `task`, to be made as `spec`
    /// says and to start from `first`. The caller mints every id.
    StartWorker {
        task: TaskId,
        thread: ThreadId,
        parent: ThreadId,
        spec: ThreadSpec,
        first: FirstTurn,
    },
}

/// What a client asks of a bot.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum BotCommand {
    /// Cancels a task and every open task under it.
    CancelTask { task: TaskId },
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
    /// The bot started `thread` for `task`, to be made as `spec` says.
    WorkerStarted {
        task: TaskId,
        thread: ThreadId,
        parent: ThreadId,
        #[serde(flatten)]
        spec: ThreadSpec,
        first: FirstTurn,
    },
}

/// A bot's standing thread and what it was made as.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Standing {
    pub thread: ThreadId,
    pub spec: ThreadSpec,
}

impl Standing {
    /// The provider instance the thread runs on.
    pub const fn provider(&self) -> &ProviderInstanceId {
        &self.spec.provider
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

    /// The tasks that are queued or being worked on.
    pub fn open_tasks(&self) -> impl Iterator<Item = &Task> {
        self.tasks.values().filter(|t| t.phase.is_open())
    }

    /// The task a worker thread was started for, and the worker.
    pub fn worker(&self, thread: ThreadId) -> Option<(&Task, &Worker)> {
        self.tasks.values().find_map(|task| {
            task.workers
                .iter()
                .find(|w| w.thread == thread)
                .map(|w| (task, w))
        })
    }

    /// The tasks under `task`, at any depth, that are open, oldest first.
    fn open_below(&self, task: TaskId) -> Vec<TaskId> {
        let mut found = Vec::new();
        let mut frontier = vec![task];
        while let Some(parent) = frontier.pop() {
            for child in self.tasks.values().filter(|t| t.parent == Some(parent)) {
                if child.phase.is_open() {
                    found.push(child.id);
                }
                frontier.push(child.id);
            }
        }
        found.sort_by_key(|id| self.tasks.get(id).map(|t| (t.created_at, *id)));
        found
    }
}

impl Bot {
    /// Folds an event about the bot's tasks and their workers. The events
    /// about the bot itself are folded by [`BotStream::apply`].
    fn apply_task(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        match event {
            BotEvent::TaskSubmitted {
                task,
                title,
                brief,
                project,
            } => self.add_task(
                Task::new(*task, None, title, brief, *project, TaskPhase::Queued, at),
                at,
            )?,
            BotEvent::SubtaskCreated {
                task,
                parent,
                title,
                brief,
            } => {
                let project = self.open_in(*parent)?.project;
                self.add_task(
                    Task::new(
                        *task,
                        Some(*parent),
                        title,
                        brief,
                        project,
                        TaskPhase::Working,
                        at,
                    ),
                    at,
                )?;
            }
            BotEvent::TaskStarted { task } => {
                let found = self.edit_task(*task, at)?;
                if found.phase != TaskPhase::Queued {
                    return Err(Ignored::TaskNotOpen(*task));
                }
                found.phase = TaskPhase::Working;
            }
            BotEvent::TaskReported { task, line } => {
                self.open_in(*task)?;
                self.edit_task(*task, at)?.journal.push(JournalLine {
                    at,
                    line: line.clone(),
                });
            }
            BotEvent::TaskFinished { task, outcome } => {
                self.open_in(*task)?;
                let found = self.edit_task(*task, at)?;
                found.phase = match outcome {
                    TaskOutcome::Done { .. } => TaskPhase::Done,
                    TaskOutcome::Failed { .. } => TaskPhase::Failed,
                };
                found.outcome = Some(outcome.clone());
            }
            BotEvent::TaskCancelled { task } => {
                self.open_in(*task)?;
                self.edit_task(*task, at)?.phase = TaskPhase::Cancelled;
            }
            BotEvent::WorkerStarted {
                task,
                thread,
                parent,
                spec,
                first,
            } => {
                if self.worker(*thread).is_some() {
                    return Err(Ignored::WorkerExists(*thread));
                }
                self.open_in(*task)?;
                self.edit_task(*task, at)?.workers.push(Worker {
                    thread: *thread,
                    parent: *parent,
                    spec: spec.clone(),
                    first: first.clone(),
                });
            }
            BotEvent::BotRegistered { .. }
            | BotEvent::BotRenamed { .. }
            | BotEvent::BotDescribed { .. }
            | BotEvent::BotRevived
            | BotEvent::BotRemoved
            | BotEvent::StandingThreadOpened { .. } => {}
        }
        Ok(())
    }

    /// The task, which an event may change only while it is open.
    fn open_in(&self, id: TaskId) -> Result<&Task, Ignored> {
        let task = self.tasks.get(&id).ok_or(Ignored::TaskNotFound(id))?;
        if task.phase.is_open() {
            Ok(task)
        } else {
            Err(Ignored::TaskNotOpen(id))
        }
    }

    fn edit_task(&mut self, id: TaskId, at: Timestamp) -> Result<&mut Task, Ignored> {
        let task = self.tasks.get_mut(&id).ok_or(Ignored::TaskNotFound(id))?;
        task.updated_at = at;
        Ok(task)
    }

    fn add_task(&mut self, task: Task, _at: Timestamp) -> Result<(), Ignored> {
        if self.tasks.contains_key(&task.id) {
            return Err(Ignored::TaskExists(task.id));
        }
        self.tasks.insert(task.id, task);
        Ok(())
    }

    fn known_task(&self, id: TaskId) -> Result<&Task, Rejection> {
        self.tasks
            .get(&id)
            .ok_or(Rejection::NoSuchTask { task: id })
    }

    /// The task, which must be open.
    fn open_task(&self, id: TaskId) -> Result<&Task, Rejection> {
        let task = self.known_task(id)?;
        if task.phase.is_open() {
            Ok(task)
        } else {
            Err(Rejection::TaskNotOpen {
                task: id,
                phase: task.phase,
            })
        }
    }

    /// The events that end `task` as the bot reported, and cancel each open
    /// task below it: a task cannot outlive its parent.
    fn end(&self, task: TaskId, outcome: TaskOutcome) -> Vec<BotEvent> {
        let mut events = vec![BotEvent::TaskFinished { task, outcome }];
        events.extend(
            self.open_below(task)
                .into_iter()
                .map(|task| BotEvent::TaskCancelled { task }),
        );
        events
    }

    /// The events that cancel `task` and each open task below it.
    fn cancel(&self, task: TaskId) -> Vec<BotEvent> {
        let mut events = vec![BotEvent::TaskCancelled { task }];
        events.extend(
            self.open_below(task)
                .into_iter()
                .map(|task| BotEvent::TaskCancelled { task }),
        );
        events
    }

    fn submit(
        &self,
        task: TaskId,
        title: &str,
        brief: &str,
        project: Option<ProjectId>,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.tasks.get(&task) {
            let same = existing.parent.is_none()
                && existing.title == title
                && existing.brief == brief
                && existing.project == project;
            return if same {
                Ok(vec![])
            } else {
                Err(Rejection::AlreadyExists)
            };
        }
        if self.removed {
            return Err(Rejection::Removed);
        }
        if self.standing.is_none() {
            return Err(Rejection::NoStandingThread);
        }
        if brief.trim().is_empty() {
            return Err(Rejection::EmptyMessage);
        }
        Ok(vec![BotEvent::TaskSubmitted {
            task,
            title: title.to_owned(),
            brief: brief.to_owned(),
            project,
        }])
    }

    fn report(&self, task: TaskId, report: &TaskReport) -> Result<Vec<BotEvent>, Rejection> {
        let found = self.known_task(task)?;
        match report {
            TaskReport::Status { line } => {
                self.open_task(task)?;
                if line.trim().is_empty() {
                    return Err(Rejection::EmptyMessage);
                }
                Ok(vec![BotEvent::TaskReported {
                    task,
                    line: line.clone(),
                }])
            }
            TaskReport::Done { summary } => {
                if found.outcome
                    == Some(TaskOutcome::Done {
                        summary: summary.clone(),
                    })
                {
                    return Ok(vec![]);
                }
                self.open_task(task)?;
                let open: Vec<TaskId> = self
                    .tasks
                    .values()
                    .filter(|t| t.parent == Some(task) && t.phase.is_open())
                    .map(|t| t.id)
                    .collect();
                if !open.is_empty() {
                    return Err(Rejection::OpenSubtasks { task, open });
                }
                Ok(vec![BotEvent::TaskFinished {
                    task,
                    outcome: TaskOutcome::Done {
                        summary: summary.clone(),
                    },
                }])
            }
            TaskReport::Failed { reason } => {
                if found.outcome
                    == Some(TaskOutcome::Failed {
                        reason: reason.clone(),
                    })
                {
                    return Ok(vec![]);
                }
                self.open_task(task)?;
                Ok(self.end(
                    task,
                    TaskOutcome::Failed {
                        reason: reason.clone(),
                    },
                ))
            }
        }
    }

    fn subtask(
        &self,
        task: TaskId,
        parent: TaskId,
        title: &str,
        brief: &str,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.tasks.get(&task) {
            let same = existing.parent == Some(parent)
                && existing.title == title
                && existing.brief == brief;
            return if same {
                Ok(vec![])
            } else {
                Err(Rejection::AlreadyExists)
            };
        }
        self.open_task(parent)?;
        if brief.trim().is_empty() {
            return Err(Rejection::EmptyMessage);
        }
        Ok(vec![BotEvent::SubtaskCreated {
            task,
            parent,
            title: title.to_owned(),
            brief: brief.to_owned(),
        }])
    }

    fn start_worker(
        &self,
        task: TaskId,
        thread: ThreadId,
        parent: ThreadId,
        spec: &ThreadSpec,
        first: &FirstTurn,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some((found, worker)) = self.worker(thread) {
            let same = found.id == task
                && worker.parent == parent
                && &worker.spec == spec
                && &worker.first == first;
            return if same {
                Ok(vec![])
            } else {
                Err(Rejection::AlreadyExists)
            };
        }
        self.open_task(task)?;
        Ok(vec![BotEvent::WorkerStarted {
            task,
            thread,
            parent,
            spec: spec.clone(),
            first: first.clone(),
        }])
    }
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

    /// Decides the events for a fact the engine records. A fact that already
    /// holds decides to no events.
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
            ) => {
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
                if bot.as_ref().map_or("", Bot::description) != description {
                    events.push(BotEvent::BotDescribed {
                        description: description.clone(),
                    });
                }
                let current = bot.as_ref().and_then(|b| b.standing.as_ref());
                if current.is_none_or(|s| s.provider() != &spec.provider) {
                    events.push(BotEvent::StandingThreadOpened {
                        thread: *standing,
                        spec: spec.clone(),
                    });
                }
                Ok(events)
            }
            (_, None) => Err(Rejection::NotCreated),
            (BotEngineCommand::Remove, Some(bot)) if bot.removed => Ok(vec![]),
            (BotEngineCommand::Remove, Some(bot)) => {
                let mut events = Vec::new();
                let roots = bot.open_tasks().filter(|t| t.parent.is_none());
                for root in roots {
                    events.extend(bot.end(
                        root.id,
                        TaskOutcome::Failed {
                            reason: "the bot was removed".to_owned(),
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
                },
                Some(bot),
            ) => bot.submit(*task, title, brief, *project),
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
                },
                Some(bot),
            ) => bot.subtask(*task, *parent, title, brief),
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
            (event, Some(bot)) => bot.apply_task(event, at)?,
        }
        Ok(())
    }
}
