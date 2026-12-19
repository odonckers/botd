//! Task order: which of a bot's tasks come after which, and the gates that
//! hold.
//!
//! A link lives on the task that comes after. Every rule that spans links
//! (no loops, no links up or down the tree, what a task still waits on) is
//! checked here, on the bot's one stream.

use std::collections::BTreeSet;

use crate::id::{TaskId, Timestamp};
use crate::ignored::Ignored;
use crate::rejection::Rejection;
use crate::task::{MAX_LINKS, OrderKind, TaskLink, TaskPhase};

use super::{Bot, BotEvent};

impl Bot {
    /// The links that still hold `task` back: its own links to tasks that
    /// are not done, and the `start_after` links of every task above it,
    /// which a part of the work takes from the whole. A task that waits on
    /// one task both ways is listed once, as waiting to start.
    pub fn waiting_on(&self, task: TaskId) -> Vec<TaskLink> {
        let mut found: Vec<TaskLink> = Vec::new();
        let mut add = |link: TaskLink| {
            if self
                .tasks
                .get(&link.task)
                .is_some_and(|t| t.phase == TaskPhase::Done)
            {
                return;
            }
            match found.iter_mut().find(|l| l.task == link.task) {
                Some(held) if link.kind == OrderKind::StartAfter => held.kind = link.kind,
                Some(_) => {}
                None => found.push(link),
            }
        };
        let Some(own) = self.tasks.get(&task) else {
            return found;
        };
        own.after().for_each(&mut add);
        for ancestor in self.ancestors(task) {
            if let Some(above) = self.tasks.get(&ancestor) {
                above
                    .after()
                    .filter(|l| l.kind == OrderKind::StartAfter)
                    .for_each(&mut add);
            }
        }
        found
    }

    /// The tasks that come after `task`, in id order.
    pub fn before(&self, task: TaskId) -> Vec<TaskId> {
        self.tasks
            .values()
            .filter(|t| t.after.contains_key(&task))
            .map(|t| t.id)
            .collect()
    }

    /// The other tasks whose [`waiting_on`](Self::waiting_on) can change
    /// when `task` does: the tasks below it, which take its start links, and
    /// the tasks that come after it, with the tasks below them.
    pub fn held_through(&self, task: TaskId) -> BTreeSet<TaskId> {
        let mut found = self.below(task);
        for after in self.before(task) {
            found.insert(after);
            found.extend(self.below(after));
        }
        found.remove(&task);
        found
    }

    /// Refuses when `task` may not yet do what `step` holds back: start
    /// work, for [`OrderKind::StartAfter`], or finish, for
    /// [`OrderKind::FinishAfter`], which every link holds back.
    pub(super) fn free_to(&self, task: TaskId, step: OrderKind) -> Result<(), Rejection> {
        let waiting_on: Vec<TaskId> = self
            .waiting_on(task)
            .into_iter()
            .filter(|l| step == OrderKind::FinishAfter || l.kind == OrderKind::StartAfter)
            .map(|l| l.task)
            .collect();
        if waiting_on.is_empty() {
            Ok(())
        } else {
            Err(Rejection::TaskWaiting { task, waiting_on })
        }
    }

    /// Decides a link: `Some(kind)` makes `task` come after `after`, or
    /// changes what it waits for; `None` takes the link away. A link that
    /// already holds, or one taken away that was never there, records
    /// nothing.
    pub(super) fn order(
        &self,
        task: TaskId,
        after: TaskId,
        kind: Option<OrderKind>,
    ) -> Result<Vec<BotEvent>, Rejection> {
        let found = self.open_task(task)?;
        let held = found.after.get(&after).copied();
        let Some(kind) = kind else {
            return Ok(held
                .map(|_| BotEvent::TaskUnordered { task, after })
                .into_iter()
                .collect());
        };
        if held == Some(kind) {
            return Ok(vec![]);
        }
        self.check_target(task, after)?;
        if held.is_none() && found.after.len() >= MAX_LINKS {
            return Err(Rejection::TooManyLinks {
                task,
                limit: MAX_LINKS,
            });
        }
        let mut waits = BTreeSet::from([task]);
        if kind == OrderKind::StartAfter {
            waits.extend(self.below(task));
        }
        if self.needs(after).iter().any(|t| waits.contains(t)) {
            return Err(Rejection::OrderLoop { task, after });
        }
        Ok(vec![BotEvent::TaskOrdered { task, after, kind }])
    }

    /// Decides the links of a task being made now, under `parent` when it is
    /// a subtask. Nothing comes after a new task and it has nothing below it,
    /// so only a link to itself or a task above it would make a loop. A task
    /// named twice keeps its last kind.
    pub(super) fn order_new(
        &self,
        task: TaskId,
        parent: Option<TaskId>,
        links: &[TaskLink],
    ) -> Result<Vec<BotEvent>, Rejection> {
        let mut kinds: Vec<TaskLink> = Vec::new();
        for link in links {
            match kinds.iter_mut().find(|l| l.task == link.task) {
                Some(held) => held.kind = link.kind,
                None => kinds.push(*link),
            }
        }
        if kinds.len() > MAX_LINKS {
            return Err(Rejection::TooManyLinks {
                task,
                limit: MAX_LINKS,
            });
        }
        let above: Vec<TaskId> = parent
            .into_iter()
            .chain(parent.into_iter().flat_map(|p| self.ancestors(p)))
            .collect();
        kinds
            .into_iter()
            .map(|link| {
                if link.task == task || above.contains(&link.task) {
                    return Err(Rejection::OrderLoop {
                        task,
                        after: link.task,
                    });
                }
                self.known_task(link.task)?;
                self.check_ends_well(link.task)?;
                Ok(BotEvent::TaskOrdered {
                    task,
                    after: link.task,
                    kind: link.kind,
                })
            })
            .collect()
    }

    /// Folds a link added or taken away.
    pub(super) fn apply_order(&mut self, event: &BotEvent, at: Timestamp) -> Result<(), Ignored> {
        match event {
            BotEvent::TaskOrdered { task, after, kind } => {
                if !self.tasks.contains_key(after) {
                    return Err(Ignored::TaskNotFound(*after));
                }
                self.edit_open(*task, at)?.after.insert(*after, *kind);
            }
            BotEvent::TaskUnordered { task, after } => {
                self.edit_open(*task, at)?.after.remove(after);
            }
            // Dispatched elsewhere by `BotStream::apply`.
            _ => {}
        }
        Ok(())
    }

    /// The task a link names must be another of the bot's tasks, not one up
    /// or down the tree from `task`, and able still to be done.
    fn check_target(&self, task: TaskId, after: TaskId) -> Result<(), Rejection> {
        self.known_task(after)?;
        if after == task
            || self.ancestors(task).contains(&after)
            || self.below(task).contains(&after)
        {
            return Err(Rejection::OrderLoop { task, after });
        }
        self.check_ends_well(after)
    }

    /// A task that failed or was cancelled will never be done, so nothing
    /// can come after it.
    fn check_ends_well(&self, after: TaskId) -> Result<(), Rejection> {
        let phase = self.known_task(after)?.phase;
        match phase {
            TaskPhase::Failed | TaskPhase::Cancelled => {
                Err(Rejection::TaskNotOpen { task: after, phase })
            }
            TaskPhase::Queued | TaskPhase::Working | TaskPhase::Done => Ok(()),
        }
    }

    /// The tasks above `task`, nearest first.
    fn ancestors(&self, task: TaskId) -> Vec<TaskId> {
        let mut found = Vec::new();
        let mut at = self.tasks.get(&task).and_then(|t| t.parent);
        while let Some(parent) = at {
            if found.contains(&parent) {
                break;
            }
            found.push(parent);
            at = self.tasks.get(&parent).and_then(|t| t.parent);
        }
        found
    }

    /// The tasks below `task`, at any depth.
    fn below(&self, task: TaskId) -> BTreeSet<TaskId> {
        let mut found = BTreeSet::new();
        let mut frontier = vec![task];
        while let Some(parent) = frontier.pop() {
            for child in self.tasks.values().filter(|t| t.parent == Some(parent)) {
                if found.insert(child.id) {
                    frontier.push(child.id);
                }
            }
        }
        found
    }

    /// Every open task that `task` cannot get past until it is done,
    /// directly or through others: the tasks it comes after, its open
    /// subtasks, and the tasks a task above it waits to start on. A task that
    /// ended needs nothing.
    fn needs(&self, task: TaskId) -> BTreeSet<TaskId> {
        let mut seen = BTreeSet::new();
        let mut frontier = vec![task];
        while let Some(at) = frontier.pop() {
            if !seen.insert(at) {
                continue;
            }
            let Some(found) = self.tasks.get(&at) else {
                continue;
            };
            if !found.phase.is_open() {
                continue;
            }
            frontier.extend(found.after.keys());
            frontier.extend(
                self.tasks
                    .values()
                    .filter(|t| t.parent == Some(at) && t.phase.is_open())
                    .map(|t| t.id),
            );
            for ancestor in self.ancestors(at) {
                if let Some(above) = self.tasks.get(&ancestor) {
                    frontier.extend(
                        above
                            .after()
                            .filter(|l| l.kind == OrderKind::StartAfter)
                            .map(|l| l.task),
                    );
                }
            }
        }
        seen
    }
}
