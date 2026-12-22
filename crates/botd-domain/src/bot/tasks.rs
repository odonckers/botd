//! A bot's tasks: how an event folds into them and how a command about one
//! is decided.
//!
//! The rules that span a bot's tasks are checked here, in one place, because
//! the bot's stream has one writer: a parent is done only when every subtask
//! is, ending a task ends what is under it, and a task takes only so many
//! worker threads.

use crate::id::TaskId;
use crate::id::{ProjectId, ThreadId, Timestamp};
use crate::ignored::Ignored;
use crate::rejection::Rejection;
use crate::task::{
    JournalKind, JournalLine, MAX_WORKER_DEPTH, MAX_WORKERS, OrderKind, Task, TaskLink,
    TaskOutcome, TaskPhase, TaskReport, Worker,
};
use crate::text::TextField;
use crate::thread::FirstTurn;
use crate::vocab::ThreadSpec;

use super::{Bot, BotEvent};

/// What a new task, subtask or task made from a thought must say: a title
/// that fits, which may be empty, and a brief that says something.
pub(super) fn check_new_task(title: &str, brief: &str) -> Result<(), Rejection> {
    TextField::Title.check(title)?;
    TextField::Brief.require(brief)
}

/// A command that asks again for what exists holds, and one that asks for
/// something else under the same id is refused.
fn already(same: bool) -> Result<Vec<BotEvent>, Rejection> {
    if same {
        Ok(vec![])
    } else {
        Err(Rejection::AlreadyExists)
    }
}

impl BotEvent {
    /// The task the event is about, if it is about one.
    pub const fn task(&self) -> Option<TaskId> {
        match self {
            Self::TaskSubmitted { task, .. }
            | Self::TaskStarted { task }
            | Self::TaskReported { task, .. }
            | Self::TaskFinished { task, .. }
            | Self::TaskCancelled { task }
            | Self::SubtaskCreated { task, .. }
            | Self::TaskOrdered { task, .. }
            | Self::TaskUnordered { task, .. }
            | Self::TaskNoted { task, .. }
            | Self::TaskCreated { task, .. }
            | Self::TaskReceived { task, .. }
            | Self::WorkerStarted { task, .. } => Some(*task),
            Self::CaptureFiled { filed, .. } => Some(filed.task()),
            Self::CaptureStored { .. }
            | Self::TaskHandedOff { .. }
            | Self::HandedOffEnded { .. }
            | Self::BotRegistered { .. }
            | Self::BotRenamed { .. }
            | Self::BotDescribed { .. }
            | Self::BotRevived
            | Self::BotRemoved
            | Self::StandingThreadOpened { .. } => None,
        }
    }
}

impl Bot {
    /// Folds an event about the bot's tasks and their workers, the ones that
    /// make a task from a thought included. [`BotStream::apply`](super::BotStream::apply)
    /// says which events come here.
    pub(super) fn apply_task(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        match event {
            BotEvent::TaskSubmitted {
                task,
                title,
                brief,
                project,
            } => self.add_task(Task::new(
                *task,
                None,
                title,
                brief,
                *project,
                TaskPhase::Queued,
                at,
            ))?,
            BotEvent::SubtaskCreated {
                task,
                parent,
                title,
                brief,
            } => {
                self.add_child(*task, *parent, title, brief, at)?;
            }
            BotEvent::TaskCreated {
                task,
                title,
                brief,
                project,
            } => self.add_task(Task::new(
                *task,
                None,
                title,
                brief,
                *project,
                TaskPhase::Working,
                at,
            ))?,
            BotEvent::TaskNoted { task, note } => {
                self.edit_open(*task, at)?.journal.push(JournalLine {
                    at,
                    kind: JournalKind::Note,
                    line: note.clone(),
                });
            }
            BotEvent::TaskStarted { task } => {
                if self.open_in(*task)?.phase != TaskPhase::Queued {
                    return Err(Ignored::TaskNotOpen(*task));
                }
                self.edit_open(*task, at)?.phase = TaskPhase::Working;
            }
            BotEvent::TaskReported { task, line } => {
                self.edit_open(*task, at)?.journal.push(JournalLine {
                    at,
                    kind: JournalKind::Status,
                    line: line.clone(),
                });
            }
            BotEvent::TaskFinished { task, outcome } => {
                let found = self.edit_open(*task, at)?;
                found.phase = match outcome {
                    TaskOutcome::Done { .. } => TaskPhase::Done,
                    TaskOutcome::Failed { .. } => TaskPhase::Failed,
                };
                found.outcome = Some(outcome.clone());
                found.release_workers();
            }
            BotEvent::TaskCancelled { task } => {
                let found = self.edit_open(*task, at)?;
                found.phase = TaskPhase::Cancelled;
                found.release_workers();
            }
            BotEvent::WorkerStarted {
                task,
                thread,
                parent,
                spec,
                first,
            } => {
                let worker = Worker {
                    thread: *thread,
                    parent: *parent,
                    spec: spec.clone(),
                    first: Some(first.clone()),
                };
                self.add_worker(*task, worker, at)?;
            }
            // Dispatched to the bot or its captures by `BotStream::apply`.
            _ => {}
        }
        Ok(())
    }

    /// A replayed subtask keeps its parent’s peer restriction.
    fn add_child(
        &mut self,
        task: TaskId,
        parent: TaskId,
        title: &str,
        brief: &str,
        at: Timestamp,
    ) -> Result<(), Ignored> {
        let root = self.open_in(parent)?;
        let mut child = Task::new(
            task,
            Some(parent),
            title,
            brief,
            root.project,
            TaskPhase::Working,
            at,
        );
        if root.peer_command.is_some() {
            child.peer_command = root.peer_command;
            child.hops = root.hops;
        }
        self.add_task(child)
    }

    /// A worker on an open task, once.
    fn add_worker(&mut self, task: TaskId, worker: Worker, at: Timestamp) -> Result<(), Ignored> {
        if self.worker(worker.thread).is_some() {
            return Err(Ignored::WorkerExists(worker.thread));
        }
        self.edit_open(task, at)?.workers.push(worker);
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

    /// The open task, stamped as changed at `at`. It checks first: an event
    /// that is ignored leaves no trace.
    pub(super) fn edit_open(&mut self, id: TaskId, at: Timestamp) -> Result<&mut Task, Ignored> {
        self.open_in(id)?;
        let task = self.tasks.get_mut(&id).ok_or(Ignored::TaskNotFound(id))?;
        task.updated_at = at;
        Ok(task)
    }

    pub(super) fn add_task(&mut self, task: Task) -> Result<(), Ignored> {
        if self.tasks.contains_key(&task.id) {
            return Err(Ignored::TaskExists(task.id));
        }
        self.tasks.insert(task.id, task);
        Ok(())
    }

    pub(super) fn known_task(&self, id: TaskId) -> Result<&Task, Rejection> {
        self.tasks
            .get(&id)
            .filter(|task| task.peer_command.is_none())
            .ok_or(Rejection::NoSuchTask { task: id })
    }

    /// The task, which must be open: the rule a fact about a task is held to,
    /// for whoever asks it on the bot's behalf.
    pub fn open_task(&self, id: TaskId) -> Result<&Task, Rejection> {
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

    /// The events that end `task` with `event`, and cancel each open task
    /// below it: a task cannot outlive its parent.
    pub(super) fn close(&self, task: TaskId, event: BotEvent) -> Vec<BotEvent> {
        let mut events = vec![event];
        events.extend(
            self.open_below(task)
                .into_iter()
                .map(|task| BotEvent::TaskCancelled { task }),
        );
        events
    }

    /// The events that cancel `task` and each open task below it.
    pub(super) fn cancel(&self, task: TaskId) -> Vec<BotEvent> {
        self.close(task, BotEvent::TaskCancelled { task })
    }

    pub(super) fn submit(
        &self,
        task: TaskId,
        title: &str,
        brief: &str,
        project: Option<ProjectId>,
        after: &[TaskLink],
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.tasks.get(&task) {
            return already(
                existing.peer_command.is_none()
                    && existing.filed_as(None, title, brief)
                    && existing.project == project,
            );
        }
        if self.removed {
            return Err(Rejection::Removed);
        }
        if self.standing.is_none() {
            return Err(Rejection::NoStandingThread);
        }
        check_new_task(title, brief)?;
        let mut events = vec![BotEvent::TaskSubmitted {
            task,
            title: title.to_owned(),
            brief: brief.to_owned(),
            project,
        }];
        events.extend(self.order_new(task, None, after)?);
        Ok(events)
    }

    pub(super) fn report(
        &self,
        task: TaskId,
        report: &TaskReport,
    ) -> Result<Vec<BotEvent>, Rejection> {
        let found = self.known_task(task)?;
        let (field, text) = report.text();
        let Some(outcome) = report.outcome() else {
            self.open_task(task)?;
            field.require(text)?;
            return Ok(vec![BotEvent::TaskReported {
                task,
                line: text.to_owned(),
            }]);
        };
        // Reporting the outcome a task already ended with holds.
        if found.outcome.as_ref() == Some(&outcome) {
            return Ok(vec![]);
        }
        self.open_task(task)?;
        field.check(text)?;
        if matches!(outcome, TaskOutcome::Done { .. }) {
            let open: Vec<TaskId> = self
                .tasks
                .values()
                .filter(|t| t.parent == Some(task) && t.phase.is_open())
                .map(|t| t.id)
                .collect();
            if !open.is_empty() {
                return Err(Rejection::OpenSubtasks { task, open });
            }
            let handed = self.handed_open_under(task);
            if !handed.is_empty() {
                return Err(Rejection::HandedOffOpen { task, open: handed });
            }
            self.free_to(task, OrderKind::FinishAfter)?;
        }
        Ok(self.close(task, BotEvent::TaskFinished { task, outcome }))
    }

    pub(super) fn subtask(
        &self,
        task: TaskId,
        parent: TaskId,
        title: &str,
        brief: &str,
        after: &[TaskLink],
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some(existing) = self.tasks.get(&task) {
            return already(existing.filed_as(Some(parent), title, brief));
        }
        self.open_task(parent)?;
        check_new_task(title, brief)?;
        let mut events = vec![BotEvent::SubtaskCreated {
            task,
            parent,
            title: title.to_owned(),
            brief: brief.to_owned(),
        }];
        events.extend(self.order_new(task, Some(parent), after)?);
        Ok(events)
    }

    pub(super) fn start_worker(
        &self,
        task: TaskId,
        thread: ThreadId,
        parent: ThreadId,
        spec: &ThreadSpec,
        first: &FirstTurn,
    ) -> Result<Vec<BotEvent>, Rejection> {
        if let Some((found, worker)) = self.worker(thread) {
            // A task that ended let go of the message the worker started
            // from, so only a task that is open can say it was not the same.
            let same = found.id == task
                && worker.parent == parent
                && &worker.spec == spec
                && worker.first.as_ref().is_none_or(|held| held == first);
            return already(same);
        }
        let found = self.open_task(task)?;
        self.free_to(task, OrderKind::StartAfter)?;
        TextField::Title.check(&spec.title)?;
        TextField::Prompt.require(&first.message.text)?;
        if found.workers.len() >= MAX_WORKERS {
            return Err(Rejection::TooManyWorkers {
                task,
                limit: MAX_WORKERS,
            });
        }
        if self.worker_level(parent) >= MAX_WORKER_DEPTH {
            return Err(Rejection::WorkersTooDeep {
                limit: MAX_WORKER_DEPTH,
            });
        }
        Ok(vec![BotEvent::WorkerStarted {
            task,
            thread,
            parent,
            spec: spec.clone(),
            first: first.clone(),
        }])
    }

    /// How far below the bot's standing thread `thread` is: 0 for the
    /// standing thread, 1 for a worker it started, 2 for one that worker
    /// started.
    fn worker_level(&self, thread: ThreadId) -> usize {
        let mut level = 0;
        let mut at = thread;
        while let Some((_, worker)) = self.worker(at) {
            level += 1;
            at = worker.parent;
            if level > MAX_WORKER_DEPTH {
                break;
            }
        }
        level
    }
}
