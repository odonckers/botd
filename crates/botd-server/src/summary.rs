//! The shell's read model, kept beside the server's fold of the whole log:
//! what each event changes in the project and thread summaries and the
//! decision queue.

use std::collections::BTreeMap;

use botd_domain::{
    Bot, BotId, Event, ProjectId, ReadModel, RequestId, Task, TaskId, TaskOutcome, TaskPhase,
    Thread, ThreadId, Timestamp, TurnPhase,
};
use botd_protocol::{
    BotSummary, Decision, JournalEntry, ProjectSummary, ShellChange, ShellSnapshot, TaskDetail,
    TaskResult, TaskSummary, ThreadStatus, ThreadSummary,
};

/// The summaries as of the last folded event.
#[derive(Default)]
pub(crate) struct Shell {
    projects: BTreeMap<ProjectId, ProjectSummary>,
    threads: BTreeMap<ThreadId, ThreadSummary>,
    bots: BTreeMap<BotId, BotSummary>,
    tasks: BTreeMap<TaskId, TaskSummary>,
    /// Open decisions in the order they opened.
    decisions: Vec<Decision>,
}

impl Shell {
    pub(crate) fn snapshot(&self) -> ShellSnapshot {
        ShellSnapshot {
            projects: self.projects.values().cloned().collect(),
            threads: self.threads.values().cloned().collect(),
            decisions: self.decisions.clone(),
            bots: self.bots.values().cloned().collect(),
            tasks: self.tasks.values().cloned().collect(),
        }
    }

    /// Brings the summaries of `event`'s stream up to `model`, which has
    /// folded it, and returns what changed.
    pub(crate) fn update(&mut self, model: &ReadModel, event: &Event) -> Vec<ShellChange> {
        let mut changes = Vec::new();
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
                        changes.push(ShellChange::ProjectUpserted { project: summary });
                    }
                    None if self.projects.remove(project).is_some() => {
                        changes.push(ShellChange::ProjectRemoved { project: *project });
                    }
                    _ => {}
                }
            }
            Event::Bot { bot, .. } => {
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
                        changes.push(ShellChange::BotUpserted { bot: summary });
                    }
                    None if self.bots.remove(bot).is_some() => {
                        changes.push(ShellChange::BotRemoved { bot: *bot });
                    }
                    _ => {}
                }
                // A bot's tasks are on its stream, and stay when it is
                // removed: they end with it, and are history.
                if let Some(found) = model.bot(*bot) {
                    for task in found.tasks().values() {
                        self.task(model, found, task, &mut changes);
                    }
                }
            }
            Event::Thread { thread, .. } => {
                let Some(state) = model.thread(*thread) else {
                    return changes;
                };
                let summary = summarize(state);
                if self.threads.get(thread) != Some(&summary) {
                    self.threads.insert(*thread, summary.clone());
                    changes.push(ShellChange::ThreadUpserted { thread: summary });
                }
                // A task's summary holds its threads' decisions and
                // activity, so a worker's event may change it.
                if let (Some(bot), Some(task)) = (state.role().bot(), state.role().task())
                    && let Some(found) = model.bot(bot)
                    && let Some(task) = found.task(task)
                {
                    self.task(model, found, task, &mut changes);
                }
                let open: Vec<Decision> = open_decisions(state).collect();
                let closed: Vec<RequestId> = self
                    .decisions
                    .iter()
                    .filter(|d| d.thread == *thread && !open.iter().any(|o| o.request == d.request))
                    .map(|d| d.request)
                    .collect();
                for request in closed {
                    self.decisions.retain(|d| d.request != request);
                    changes.push(ShellChange::DecisionClosed { request });
                }
                for decision in open {
                    if !self.decisions.iter().any(|d| d.request == decision.request) {
                        self.decisions.push(decision.clone());
                        changes.push(ShellChange::DecisionOpened { decision });
                    }
                }
            }
        }
        changes
    }
}

impl Shell {
    /// Brings one task's summary up to the model.
    fn task(&mut self, model: &ReadModel, bot: &Bot, task: &Task, changes: &mut Vec<ShellChange>) {
        let summary = summarize_task(model, bot, task);
        if self.tasks.get(&summary.id) != Some(&summary) {
            self.tasks.insert(summary.id, summary.clone());
            changes.push(ShellChange::TaskUpserted { task: summary });
        }
    }
}

/// A task as the shell shows it, from its bot's stream and the streams of
/// its worker threads that exist.
fn summarize_task(model: &ReadModel, bot: &Bot, task: &Task) -> TaskSummary {
    let threads: Vec<&Thread> = task
        .workers()
        .iter()
        .filter_map(|w| model.thread(w.thread))
        .collect();
    let open: usize = threads
        .iter()
        .map(|t| t.requests().iter().filter(|r| r.is_open()).count())
        .sum();
    let open_decisions = u32::try_from(open).unwrap_or(u32::MAX);
    let latest = threads
        .iter()
        .map(|t| t.last_activity_at())
        .fold(task.updated_at(), Timestamp::max);
    TaskSummary {
        id: task.id(),
        bot: bot.id(),
        title: task.title().to_owned(),
        phase: task.phase(),
        doing: task.doing().map(str::to_owned),
        parent: task.parent(),
        project: task.project(),
        open_decisions,
        needs_user: open_decisions > 0,
        threads: threads.iter().map(|t| t.id()).collect(),
        created_at: task.created_at(),
        // To the second, so a worker's every event does not move it.
        updated_at: Timestamp(latest.0 - latest.0.rem_euclid(1000)),
    }
}

/// One task in full, if any bot has it.
pub(crate) fn task_detail(model: &ReadModel, id: TaskId) -> Option<TaskDetail> {
    let bot = model.bots().find(|b| b.task(id).is_some())?;
    let task = bot.task(id)?;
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
        summary: summarize_task(model, bot, task),
        brief: task.brief().to_owned(),
        journal: task
            .journal()
            .iter()
            .map(|l| JournalEntry {
                at: l.at,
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
    })
}

fn summarize(thread: &Thread) -> ThreadSummary {
    let count = |phase: fn(TurnPhase) -> bool| {
        let n = thread.turns().iter().filter(|t| phase(t.phase())).count();
        u32::try_from(n).unwrap_or(u32::MAX)
    };
    let open = thread.requests().iter().filter(|r| r.is_open()).count();
    let status = match thread.in_flight_turn().map(botd_domain::Turn::phase) {
        Some(TurnPhase::WaitingOnUser) => ThreadStatus::Waiting,
        Some(_) => ThreadStatus::Running,
        None => ThreadStatus::Idle,
    };
    ThreadSummary {
        id: thread.id(),
        project: thread.project(),
        title: thread.title().to_owned(),
        provider: thread.provider().clone(),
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
        open_decisions: u32::try_from(open).unwrap_or(u32::MAX),
        created_at: thread.created_at(),
        last_activity_at: thread.last_activity_at(),
    }
}

fn open_decisions(thread: &Thread) -> impl Iterator<Item = Decision> + '_ {
    thread
        .requests()
        .iter()
        .filter(|r| r.is_open())
        .map(|r| Decision {
            request: r.id(),
            thread: thread.id(),
            project: thread.project(),
            turn: r.turn(),
            details: r.details().clone(),
        })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use botd_domain::{
        ApprovalAction, BotEngineCommand, BotName, BotStream, CommandId, EngineCommand, FirstTurn,
        ItemId, ModelId, ModelSelection, PermissionMode, ProviderInstanceId, RecordedEvent,
        RequestDetails, RequestId, Sequence, TaskReport, ThreadOrigin, ThreadRole, ThreadSpec,
        ThreadStream, Tools, TurnId, UserMessage,
    };

    use super::*;

    const BOT: BotId = BotId::from_u128(0xb0);
    const STANDING: ThreadId = ThreadId::from_u128(0x51);
    const WORKER: ThreadId = ThreadId::from_u128(0x52);
    const TASK: TaskId = TaskId::from_u128(0x7a);

    /// Streams folded into one model and one shell, as the hub folds them.
    struct Log {
        model: ReadModel,
        shell: Shell,
        bot: BotStream,
        worker: ThreadStream,
        sequence: u64,
        at: i64,
        changes: Vec<ShellChange>,
    }

    fn spec() -> ThreadSpec {
        ThreadSpec {
            project: ProjectId::from_u128(1),
            title: "t".to_owned(),
            provider: ProviderInstanceId("fake".to_owned()),
            model: ModelSelection {
                model: ModelId("m".to_owned()),
                options: BTreeMap::new(),
            },
            permission_mode: PermissionMode::Auto,
            tools: Tools::all(),
            origin: ThreadOrigin::Session,
        }
    }

    impl Log {
        fn new() -> Self {
            Self {
                model: ReadModel::default(),
                shell: Shell::default(),
                bot: BotStream::new(BOT),
                worker: ThreadStream::new(WORKER),
                sequence: 0,
                at: 1_700_000_000_000,
                changes: Vec::new(),
            }
        }

        fn fold(&mut self, event: Event, version: u64) {
            self.sequence += 1;
            self.at += 400;
            let recorded = RecordedEvent {
                sequence: Sequence(self.sequence),
                version: botd_domain::StreamVersion(version),
                command: CommandId::from_u128(u128::from(self.sequence)),
                recorded_at: Timestamp(self.at),
                event,
            };
            self.model.apply(&recorded);
            self.changes
                .extend(self.shell.update(&self.model, &recorded.event));
        }

        /// What the bot's stream decides for `command`, recorded.
        fn bot(&mut self, command: &BotEngineCommand) {
            for event in self.bot.decide(command).unwrap() {
                self.bot
                    .apply(&event, Timestamp(self.at + 400))
                    .expect("fits");
                let version = self.bot.version().0;
                self.fold(Event::Bot { bot: BOT, event }, version);
            }
        }

        /// What the worker thread decides for `command`, recorded.
        fn worker(&mut self, command: &EngineCommand) {
            for event in self.worker.decide_engine(command).unwrap() {
                self.worker
                    .apply(&event, Timestamp(self.at + 400))
                    .expect("fits");
                let version = self.worker.version().0;
                self.fold(
                    Event::Thread {
                        thread: WORKER,
                        event,
                    },
                    version,
                );
            }
        }

        /// The task changes since the last call.
        fn tasks(&mut self) -> Vec<TaskSummary> {
            std::mem::take(&mut self.changes)
                .into_iter()
                .filter_map(|c| match c {
                    ShellChange::TaskUpserted { task } => Some(task),
                    _ => None,
                })
                .collect()
        }
    }

    fn started_task() -> Log {
        let mut log = Log::new();
        log.bot(&BotEngineCommand::Declare {
            name: BotName::new("chief").unwrap(),
            description: String::new(),
            standing: STANDING,
            spec: spec(),
        });
        log.bot(&BotEngineCommand::SubmitTask {
            task: TASK,
            title: "Build it".to_owned(),
            brief: "Build the thing.".to_owned(),
            project: None,
        });
        log
    }

    #[test]
    fn a_task_is_listed_as_it_is_filed_reported_and_ended() {
        let mut log = started_task();
        let [filed] = log.tasks().try_into().expect("one upsert");
        assert_eq!(
            (filed.id, filed.bot, filed.phase),
            (TASK, BOT, TaskPhase::Queued)
        );
        assert!(filed.doing.is_none() && filed.threads.is_empty() && !filed.needs_user);
        assert_eq!(log.shell.snapshot().tasks, [filed]);

        log.bot(&BotEngineCommand::StartTask { task: TASK });
        log.bot(&BotEngineCommand::ReportTask {
            task: TASK,
            report: TaskReport::Status {
                line: "Reading.".to_owned(),
            },
        });
        let seen = log.tasks();
        assert_eq!(seen.last().unwrap().phase, TaskPhase::Working);
        assert_eq!(seen.last().unwrap().doing.as_deref(), Some("Reading."));

        log.bot(&BotEngineCommand::ReportTask {
            task: TASK,
            report: TaskReport::Done {
                summary: "Built.".to_owned(),
            },
        });
        let [ended] = log.tasks().try_into().expect("one upsert");
        assert_eq!(ended.phase, TaskPhase::Done);
        assert_eq!(ended.doing, None, "a finished task is doing nothing");
        let detail = task_detail(&log.model, TASK).unwrap();
        assert_eq!(
            detail.outcome,
            Some(TaskResult::Done {
                summary: "Built.".to_owned()
            })
        );
        assert_eq!(detail.journal.len(), 1);
        assert!(task_detail(&log.model, TaskId::from_u128(0x99)).is_none());
    }

    #[test]
    fn a_workers_decisions_and_activity_reach_its_tasks_summary() {
        let mut log = started_task();
        log.tasks();
        let turn = TurnId::from_u128(0x100);
        let first = FirstTurn {
            turn,
            item: ItemId::from_u128(0x200),
            message: UserMessage {
                text: "Work.".to_owned(),
                attachments: Vec::new(),
            },
        };
        log.bot(&BotEngineCommand::StartWorker {
            task: TASK,
            thread: WORKER,
            parent: STANDING,
            spec: spec(),
            first: first.clone(),
        });
        // The worker is not a thread of the task until it exists.
        assert!(log.tasks().iter().all(|t| t.threads.is_empty()));

        log.worker(&EngineCommand::CreateForBot {
            spec: spec(),
            role: ThreadRole::Worker {
                bot: BOT,
                task: TASK,
                parent: STANDING,
            },
            first: Some(first),
        });
        let seen = log.tasks();
        assert_eq!(seen.last().unwrap().threads, [WORKER]);
        let snapshot = log.shell.snapshot();
        let thread = snapshot.thread(WORKER).expect("the thread is in the shell");
        assert_eq!((thread.task, thread.parent), (Some(TASK), Some(STANDING)));
        assert_eq!(thread.bot, Some(BOT));

        log.worker(&EngineCommand::StartTurn { turn });
        log.worker(&EngineCommand::ConfirmTurnStarted { turn });
        log.worker(&EngineCommand::OpenRequest {
            turn,
            request: RequestId::from_u128(0x300),
            details: RequestDetails::Approval {
                action: ApprovalAction::Command,
                summary: "rm".to_owned(),
                options: Vec::new(),
            },
        });
        let seen = log.tasks();
        let last = seen.last().unwrap();
        assert_eq!((last.open_decisions, last.needs_user), (1, true));
        // To the second: no two summaries differ by activity inside one.
        assert_eq!(last.updated_at.0 % 1000, 0);
        let again = log.shell.snapshot().task(TASK).cloned().unwrap();
        assert_eq!(&again, last);
    }
}
