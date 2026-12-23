//! The shell's read model, kept beside the server's fold of the whole log:
//! what each event changes in the project and thread summaries and the
//! decision queue.

use std::collections::{BTreeMap, BTreeSet};

use botd_domain::{
    Bot, BotId, Event, ProjectId, ReadModel, Task, TaskId, TaskOutcome, TaskPhase, Thread,
    ThreadId, ThreadState, Timestamp, TurnId, TurnPhase,
};
use botd_protocol::{
    AgentDecision, BotSummary, Decision, JournalEntry, ProjectSummary, ShellChange, ShellSnapshot,
    TaskDetail, TaskResult, TaskSummary, ThreadStatus, ThreadSummary,
};

/// Why a task's summary is being brought up to date.
#[derive(Clone, Copy)]
enum Cause {
    /// An event on the bot's stream names the task.
    Record,
    /// A thread's event moved what the summary holds of its threads.
    Activity,
}

/// What one event did to the shell.
#[derive(Default)]
pub(crate) struct Update {
    /// What clients of the shell are told.
    pub(crate) changes: Vec<ShellChange>,
    /// The tasks the event moved into `done` or `failed`, from any other
    /// phase or from none.
    pub(crate) ended: Vec<TaskSummary>,
}

/// The summaries as of the last folded event.
#[derive(Default)]
pub(crate) struct Shell {
    projects: BTreeMap<ProjectId, ProjectSummary>,
    threads: BTreeMap<ThreadId, ThreadSummary>,
    bots: BTreeMap<BotId, BotSummary>,
    tasks: BTreeMap<TaskId, TaskSummary>,
    /// Open harness requests in the order they opened.
    decisions: Vec<Decision>,
    /// Open decisions agents raised and attention items, in the order they
    /// opened.
    agent_decisions: Vec<AgentDecision>,
}

impl Shell {
    fn session(&self, id: ThreadId) -> bool {
        self.threads
            .get(&id)
            .is_some_and(|thread| thread.bot.is_none())
    }

    /// The general shell never doubles as a bot name index. Even the title
    /// and path of a bot's home project can reveal its name.
    pub(crate) fn sessions(&self, homes: &std::path::Path) -> ShellSnapshot {
        let mut view = self.snapshot();
        view.projects
            .retain(|p| !std::path::Path::new(&p.root).starts_with(homes));
        view.threads.retain(|t| t.bot.is_none());
        view.decisions.retain(|d| self.session(d.thread));
        view.agent_decisions.retain(|d| self.session(d.thread));
        view.bots.clear();
        view.tasks.clear();
        view
    }

    pub(crate) fn session_changes(
        &self,
        event: &botd_protocol::ShellEvent,
        homes: &std::path::Path,
    ) -> botd_protocol::ShellEvent {
        let changes = event
            .changes
            .iter()
            .filter(|change| match change {
                ShellChange::ProjectUpserted { project } => {
                    !std::path::Path::new(&project.root).starts_with(homes)
                }
                ShellChange::ThreadUpserted { thread } => thread.bot.is_none(),
                ShellChange::DecisionOpened { decision } => self.session(decision.thread),
                ShellChange::AgentDecisionOpened { decision } => self.session(decision.thread),
                ShellChange::ProjectRemoved { .. }
                | ShellChange::DecisionClosed { .. }
                | ShellChange::AgentDecisionClosed { .. } => true,
                _ => false,
            })
            .cloned()
            .collect();
        botd_protocol::ShellEvent { changes }
    }

    pub(crate) fn snapshot(&self) -> ShellSnapshot {
        ShellSnapshot {
            projects: self.projects.values().cloned().collect(),
            threads: self.threads.values().cloned().collect(),
            decisions: self.decisions.clone(),
            agent_decisions: self.agent_decisions.clone(),
            bots: self.bots.values().cloned().collect(),
            tasks: self.tasks.values().cloned().collect(),
        }
    }

    /// Brings the summaries of `event`'s stream up to `model`, which has
    /// folded it, and returns what changed. `at` is when the event was
    /// recorded, which an entry that opens with it is raised at.
    pub(crate) fn update(&mut self, model: &ReadModel, event: &Event, at: Timestamp) -> Update {
        let mut out = Update::default();
        match event {
            Event::Project { project, .. } => {
                let now = model
                    .project(*project)
                    .filter(|p| !p.is_removed())
                    .map(|p| ProjectSummary {
                        id: p.id(),
                        title: p.title().to_owned(),
                        root: p.root().to_owned(),
                        created_at: p.created_at(),
                    });
                match now {
                    Some(summary) if self.projects.get(project) != Some(&summary) => {
                        self.projects.insert(*project, summary.clone());
                        out.changes
                            .push(ShellChange::ProjectUpserted { project: summary });
                    }
                    None if self.projects.remove(project).is_some() => {
                        out.changes
                            .push(ShellChange::ProjectRemoved { project: *project });
                    }
                    _ => {}
                }
            }
            Event::Bot { bot, event } => {
                let now = model
                    .bot(*bot)
                    .filter(|b| !b.is_removed())
                    .map(|b| BotSummary {
                        id: b.id(),
                        name: b.name().to_string(),
                        description: b.description().to_owned(),
                        standing_thread: b.standing().map(|s| s.thread),
                    });
                match now {
                    Some(summary) if self.bots.get(bot) != Some(&summary) => {
                        self.bots.insert(*bot, summary.clone());
                        out.changes.push(ShellChange::BotUpserted { bot: summary });
                    }
                    None if self.bots.remove(bot).is_some() => {
                        out.changes.push(ShellChange::BotRemoved { bot: *bot });
                    }
                    _ => {}
                }
                // A bot's tasks are on its stream, and stay when it is
                // removed: they end with it, and are history. An event
                // moves the task it names.
                // What a task waits on is read through its links, so the
                // tasks held through it move with it.
                if let Some(task) = event.task() {
                    self.task(model, *bot, task, Cause::Record, &mut out);
                    let held = model.bot(*bot).map(|b| b.held_through(task));
                    for other in held.into_iter().flatten() {
                        self.task(model, *bot, other, Cause::Record, &mut out);
                    }
                }
            }
            Event::Thread { thread, .. } => {
                let Some(state) = model.thread(*thread) else {
                    return out;
                };
                let summary = summarize(state);
                if self.threads.get(thread) != Some(&summary) {
                    self.threads.insert(*thread, summary.clone());
                    out.changes
                        .push(ShellChange::ThreadUpserted { thread: summary });
                }
                let asked = self.queue_of(state, at, &mut out.changes);
                // A task's summary holds its threads' activity, so a worker's
                // event may change it, and so may a decision of the standing
                // thread that opened or closed for a task.
                let role = state.role();
                if let (Some(bot), Some(task)) = (role.bot(), role.task()) {
                    self.task(model, bot, task, Cause::Activity, &mut out);
                } else if let Some(bot) = role.standing_bot() {
                    for task in asked {
                        self.task(model, bot, task, Cause::Activity, &mut out);
                    }
                }
            }
        }
        out
    }
}

impl Shell {
    /// Brings the entries of the decision queue that are `thread`'s up to
    /// date, the harness requests and the decisions agents raised, and
    /// returns the tasks of the entries that opened or closed.
    fn queue_of(
        &mut self,
        thread: &Thread,
        at: Timestamp,
        changes: &mut Vec<ShellChange>,
    ) -> BTreeSet<TaskId> {
        let requests = reconcile(
            &mut self.decisions,
            |d| d.thread == thread.id(),
            |d| d.request,
            open_requests(thread, at).collect(),
        );
        let raised = reconcile(
            &mut self.agent_decisions,
            |d| d.thread == thread.id(),
            |d| d.decision,
            agent_decisions(thread).collect(),
        );
        let mut tasks = BTreeSet::new();
        for decision in requests.closed {
            tasks.extend(decision.task);
            changes.push(ShellChange::DecisionClosed {
                request: decision.request,
            });
        }
        for decision in requests.opened {
            tasks.extend(decision.task);
            changes.push(ShellChange::DecisionOpened { decision });
        }
        for decision in raised.closed {
            tasks.extend(decision.task);
            changes.push(ShellChange::AgentDecisionClosed {
                decision: decision.decision,
            });
        }
        for decision in raised.opened {
            tasks.extend(decision.task);
            changes.push(ShellChange::AgentDecisionOpened { decision });
        }
        tasks
    }

    /// How many entries of the decision queue wait for `task`. A task that
    /// has ended waits for nobody: what its threads still have open is
    /// taken back, and does not count while it is.
    fn waiting_on(&self, task: &Task) -> u32 {
        if !task.phase().is_open() {
            return 0;
        }
        let waiting = |t: Option<TaskId>| t == Some(task.id());
        let n = self.decisions.iter().filter(|d| waiting(d.task)).count()
            + self
                .agent_decisions
                .iter()
                .filter(|d| waiting(d.task))
                .count();
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// Brings one task's summary up to the model.
    ///
    /// A worker's every event moves the time a task was last active, which
    /// no client needs told: the new time is kept for the next snapshot, and
    /// sent with the next change to anything else the summary holds.
    fn task(
        &mut self,
        model: &ReadModel,
        bot: BotId,
        task: TaskId,
        cause: Cause,
        out: &mut Update,
    ) {
        let Some(bot) = model.bot(bot) else { return };
        let Some(found) = bot.local_task(task) else {
            return;
        };
        let summary = self.summarize_task(model, bot, found);
        let before = self.tasks.insert(task, summary.clone());
        if matches!(summary.phase, TaskPhase::Done | TaskPhase::Failed)
            && before.as_ref().map(|b| b.phase) != Some(summary.phase)
        {
            out.ended.push(summary.clone());
        }
        let sent = match (before, cause) {
            (None, _) => true,
            (Some(before), Cause::Record) => before != summary,
            (Some(before), Cause::Activity) => {
                TaskSummary {
                    updated_at: summary.updated_at,
                    ..before
                } != summary
            }
        };
        if sent {
            out.changes
                .push(ShellChange::TaskUpserted { task: summary });
        }
    }

    /// One task in full, if any bot has it.
    pub(crate) fn task_detail(&self, model: &ReadModel, id: TaskId) -> Option<TaskDetail> {
        let bot = model.bot(self.tasks.get(&id)?.bot)?;
        let task = bot.local_task(id)?;
        let outcome = match (task.outcome(), task.phase()) {
            (Some(TaskOutcome::Done { summary }), _) => Some(TaskResult::Done {
                summary: summary.clone(),
            }),
            (Some(TaskOutcome::Failed { reason }), _) => Some(TaskResult::Failed {
                reason: reason.clone(),
            }),
            (None, TaskPhase::Cancelled) => Some(TaskResult::Cancelled),
            (None, _) => None,
        };
        Some(TaskDetail {
            summary: self.summarize_task(model, bot, task),
            brief: task.brief().to_owned(),
            journal: task
                .journal()
                .iter()
                .map(|l| JournalEntry {
                    at: l.at,
                    kind: l.kind,
                    line: l.line.clone(),
                })
                .collect(),
            outcome,
            subtasks: bot
                .tasks()
                .values()
                .filter(|t| t.parent() == Some(id))
                .map(Task::id)
                .collect(),
            before: bot.before(id),
        })
    }
}

/// The task the standing thread was working in `turn`: the one the inbox
/// item the turn carries is about.
fn worked(thread: &Thread, turn: TurnId) -> Option<TaskId> {
    let item = thread.turn(turn)?.carries()?;
    thread.inbox_entry(item)?.source().task()
}

impl Shell {
    /// A task as the shell shows it, from its bot's stream, the streams of
    /// its worker threads that exist, and the decision queue.
    fn summarize_task(&self, model: &ReadModel, bot: &Bot, task: &Task) -> TaskSummary {
        let threads: Vec<&Thread> = task
            .workers()
            .iter()
            .filter_map(|w| model.thread(w.thread))
            .collect();
        let open_decisions = self.waiting_on(task);
        let latest = threads
            .iter()
            .map(|t| t.last_activity_at())
            .fold(task.updated_at(), Timestamp::max);
        TaskSummary {
            journal_len: task.journal().len(),
            id: task.id(),
            bot: bot.id(),
            title: task.title().to_owned(),
            phase: task.phase(),
            doing: task.doing().map(str::to_owned),
            parent: task.parent(),
            project: task.project(),
            after: task.after().collect(),
            waiting_on: if task.phase().is_open() {
                bot.waiting_on(task.id())
            } else {
                Vec::new()
            },
            open_decisions,
            needs_user: open_decisions > 0,
            threads: threads.iter().map(|t| t.id()).collect(),
            created_at: task.created_at(),
            updated_at: latest,
        }
    }
}

/// What a queue gained and lost when it was brought up to a thread's open
/// entries.
struct Delta<T> {
    closed: Vec<T>,
    opened: Vec<T>,
}

/// Brings the entries of `queue` that `mine` selects up to `open`, which is
/// what those entries should be now. An entry that is not open any more
/// leaves, one that is new joins the end, and one that stays is as it was.
fn reconcile<T: Clone, K: PartialEq>(
    queue: &mut Vec<T>,
    mine: impl Fn(&T) -> bool,
    key: impl Fn(&T) -> K,
    open: Vec<T>,
) -> Delta<T> {
    let closed: Vec<T> = queue
        .iter()
        .filter(|held| mine(held) && !open.iter().any(|o| key(o) == key(held)))
        .cloned()
        .collect();
    queue.retain(|held| !closed.iter().any(|c| key(c) == key(held)));
    let opened: Vec<T> = open
        .into_iter()
        .filter(|o| !queue.iter().any(|held| key(held) == key(o)))
        .collect();
    queue.extend(opened.iter().cloned());
    Delta { closed, opened }
}

fn summarize(thread: &Thread) -> ThreadSummary {
    let count = |phase: fn(TurnPhase) -> bool| {
        let n = thread.turns().iter().filter(|t| phase(t.phase())).count();
        u32::try_from(n).unwrap_or(u32::MAX)
    };
    let status = match thread.state() {
        ThreadState::Waiting => ThreadStatus::Waiting,
        ThreadState::Running => ThreadStatus::Running,
        ThreadState::Queued | ThreadState::Idle => ThreadStatus::Idle,
    };
    ThreadSummary {
        id: thread.id(),
        project: thread.project(),
        title: thread.title().to_owned(),
        profile: thread.profile().clone(),
        model: thread.model().clone(),
        permission_mode: thread.permission_mode(),
        tools: thread.tools().clone(),
        origin: thread.origin(),
        bot: thread.role().bot(),
        task: thread.role().task(),
        parent: thread.role().parent(),
        status,
        archived: thread.is_archived(),
        turns: count(|p| p != TurnPhase::Cancelled),
        queued_turns: count(|p| p == TurnPhase::Queued),
        open_decisions: u32::try_from(open_count(thread)).unwrap_or(u32::MAX),
        created_at: thread.created_at(),
        last_activity_at: thread.last_activity_at(),
    }
}

/// What waits on the person on `thread`: its open harness requests, and
/// its open decisions and attention items.
fn open_count(thread: &Thread) -> usize {
    thread.requests().iter().filter(|r| r.is_open()).count() + thread.open_decisions().count()
}

/// The task an entry of `thread`'s waits for, which the entry names or the
/// thread's role gives it: a worker serves one, and a standing thread works
/// the task of the inbox item its turn reads.
fn task_of(thread: &Thread, named: Option<TaskId>, turn: Option<TurnId>) -> Option<TaskId> {
    named
        .or_else(|| thread.role().task())
        .or_else(|| turn.and_then(|t| worked(thread, t)))
}

fn agent_decisions(thread: &Thread) -> impl Iterator<Item = AgentDecision> + '_ {
    thread.open_decisions().map(|d| AgentDecision {
        decision: d.id(),
        thread: thread.id(),
        project: thread.project(),
        task: task_of(thread, d.task(), None),
        kind: d.kind().clone(),
        question: d.question().to_owned(),
        options: d.options().to_vec(),
        raised_at: d.raised_at(),
    })
}

/// The harness requests of `thread` that are open, as they stand at `at`.
fn open_requests(thread: &Thread, at: Timestamp) -> impl Iterator<Item = Decision> + '_ {
    thread
        .requests()
        .iter()
        .filter(|r| r.is_open())
        .map(move |r| Decision {
            request: r.id(),
            thread: thread.id(),
            project: thread.project(),
            turn: r.turn(),
            details: r.details().clone(),
            task: task_of(thread, None, Some(r.turn())),
            raised_at: at,
        })
}

#[cfg(test)]
mod tests;
