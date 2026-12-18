//! The shell's read model, kept beside the server's fold of the whole log:
//! what each event changes in the project and thread summaries and the
//! decision queue.

use std::collections::{BTreeMap, BTreeSet};

use botd_domain::{
    Bot, BotEvent, BotId, Event, ProjectId, ReadModel, Task, TaskId, TaskOutcome, TaskPhase,
    Thread, ThreadId, Timestamp, TurnId, TurnPhase,
};
use botd_protocol::{
    AgentDecision, BotSummary, Decision, JournalEntry, JournalKind, ProjectSummary, ShellChange,
    ShellSnapshot, TaskDetail, TaskResult, TaskSummary, ThreadStatus, ThreadSummary,
};

/// Why a task's summary is being brought up to date.
#[derive(Clone, Copy)]
enum Cause {
    /// An event on the bot's stream names the task.
    Record,
    /// A thread's event moved what the summary holds of its threads.
    Activity,
}

/// The summaries as of the last folded event.
#[derive(Default)]
pub(crate) struct Shell {
    projects: BTreeMap<ProjectId, ProjectSummary>,
    threads: BTreeMap<ThreadId, ThreadSummary>,
    bots: BTreeMap<BotId, BotSummary>,
    tasks: BTreeMap<TaskId, TaskSummary>,
    /// Open provider requests in the order they opened.
    decisions: Vec<Decision>,
    /// Open decisions agents raised and attention items, in the order they
    /// opened.
    agent_decisions: Vec<AgentDecision>,
}

impl Shell {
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
                        changes.push(ShellChange::BotUpserted { bot: summary });
                    }
                    None if self.bots.remove(bot).is_some() => {
                        changes.push(ShellChange::BotRemoved { bot: *bot });
                    }
                    _ => {}
                }
                // A bot's tasks are on its stream, and stay when it is
                // removed: they end with it, and are history. An event
                // moves the task it names; a new standing thread moves what
                // every open task counts of its decisions.
                if let Some(task) = event.task() {
                    self.task(model, *bot, task, Cause::Record, &mut changes);
                } else if matches!(event, BotEvent::StandingThreadOpened { .. })
                    && let Some(found) = model.bot(*bot)
                {
                    for task in found.open_tasks() {
                        self.task(model, *bot, task.id(), Cause::Record, &mut changes);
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
                let turns = self.decisions_of(state, &mut changes);
                let named = self.agent_decisions_of(state, &mut changes);
                // A task's summary holds its threads' decisions and
                // activity, so a worker's event may change it, and so may
                // a decision of the standing thread while it works one, or
                // one that names the task.
                let role = state.role();
                if let (Some(bot), Some(task)) = (role.bot(), role.task()) {
                    self.task(model, bot, task, Cause::Activity, &mut changes);
                } else if let Some(bot) = role.standing_bot() {
                    let mut asked: BTreeSet<TaskId> =
                        turns.into_iter().filter_map(|t| worked(state, t)).collect();
                    asked.extend(named);
                    for task in asked {
                        self.task(model, bot, task, Cause::Activity, &mut changes);
                    }
                }
            }
        }
        changes
    }
}

impl Shell {
    /// Brings the open decisions of `thread` up to date, and returns the
    /// turns of the requests that opened or closed.
    fn decisions_of(&mut self, thread: &Thread, changes: &mut Vec<ShellChange>) -> Vec<TurnId> {
        let open: Vec<Decision> = open_decisions(thread).collect();
        let mut turns = Vec::new();
        let closed: Vec<Decision> = self
            .decisions
            .iter()
            .filter(|d| d.thread == thread.id() && !open.iter().any(|o| o.request == d.request))
            .cloned()
            .collect();
        for decision in closed {
            self.decisions.retain(|d| d.request != decision.request);
            turns.push(decision.turn);
            changes.push(ShellChange::DecisionClosed {
                request: decision.request,
            });
        }
        for decision in open {
            if !self.decisions.iter().any(|d| d.request == decision.request) {
                self.decisions.push(decision.clone());
                turns.push(decision.turn);
                changes.push(ShellChange::DecisionOpened { decision });
            }
        }
        turns
    }

    /// Brings the open decisions an agent raised on `thread`, and its
    /// attention items, up to date, and returns the tasks of the ones that
    /// opened or closed.
    fn agent_decisions_of(
        &mut self,
        thread: &Thread,
        changes: &mut Vec<ShellChange>,
    ) -> Vec<TaskId> {
        let open: Vec<AgentDecision> = agent_decisions(thread).collect();
        let mut tasks = Vec::new();
        let closed: Vec<AgentDecision> = self
            .agent_decisions
            .iter()
            .filter(|d| d.thread == thread.id() && !open.iter().any(|o| o.decision == d.decision))
            .cloned()
            .collect();
        for decision in closed {
            self.agent_decisions
                .retain(|d| d.decision != decision.decision);
            tasks.extend(decision.task);
            changes.push(ShellChange::AgentDecisionClosed {
                decision: decision.decision,
            });
        }
        for decision in open {
            if !self
                .agent_decisions
                .iter()
                .any(|d| d.decision == decision.decision)
            {
                self.agent_decisions.push(decision.clone());
                tasks.extend(decision.task);
                changes.push(ShellChange::AgentDecisionOpened { decision });
            }
        }
        tasks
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
        changes: &mut Vec<ShellChange>,
    ) {
        let Some(bot) = model.bot(bot) else { return };
        let Some(found) = bot.task(task) else { return };
        let summary = summarize_task(model, bot, found);
        let sent = match (self.tasks.insert(task, summary.clone()), cause) {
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
            changes.push(ShellChange::TaskUpserted { task: summary });
        }
    }

    /// One task in full, if any bot has it.
    pub(crate) fn task_detail(&self, model: &ReadModel, id: TaskId) -> Option<TaskDetail> {
        let bot = model.bot(self.tasks.get(&id)?.bot)?;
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
                    kind: match l.kind {
                        botd_domain::JournalKind::Status => JournalKind::Status,
                        botd_domain::JournalKind::Note => JournalKind::Note,
                    },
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
}

/// The task the standing thread was working in `turn`: the one the inbox
/// item the turn carries is about.
fn worked(thread: &Thread, turn: TurnId) -> Option<TaskId> {
    let item = thread.turn(turn)?.carries()?;
    thread.inbox_entry(item)?.source().task()
}

/// A task as the shell shows it, from its bot's stream and the streams of
/// its worker threads that exist, and of the bot's standing thread while it
/// works the task.
fn summarize_task(model: &ReadModel, bot: &Bot, task: &Task) -> TaskSummary {
    let threads: Vec<&Thread> = task
        .workers()
        .iter()
        .filter_map(|w| model.thread(w.thread))
        .collect();
    let workers: usize = threads.iter().map(|t| open_count(t)).sum();
    let standing = bot
        .standing()
        .and_then(|s| model.thread(s.thread))
        .filter(|_| task.phase().is_open());
    let asked: usize = standing.map_or(0, |s| {
        let open = s.requests().iter().filter(|r| r.is_open());
        let requests = open
            .filter(|r| worked(s, r.turn()) == Some(task.id()))
            .count();
        let raised = s
            .open_decisions()
            .filter(|d| d.task() == Some(task.id()))
            .count();
        requests + raised
    });
    let open_decisions = u32::try_from(workers + asked).unwrap_or(u32::MAX);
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
        updated_at: latest,
    }
}

fn summarize(thread: &Thread) -> ThreadSummary {
    let count = |phase: fn(TurnPhase) -> bool| {
        let n = thread.turns().iter().filter(|t| phase(t.phase())).count();
        u32::try_from(n).unwrap_or(u32::MAX)
    };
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
        open_decisions: u32::try_from(open_count(thread)).unwrap_or(u32::MAX),
        created_at: thread.created_at(),
        last_activity_at: thread.last_activity_at(),
    }
}

/// What waits on the person on `thread`: its open provider requests, and
/// its open decisions and attention items.
fn open_count(thread: &Thread) -> usize {
    thread.requests().iter().filter(|r| r.is_open()).count() + thread.open_decisions().count()
}

fn agent_decisions(thread: &Thread) -> impl Iterator<Item = AgentDecision> + '_ {
    thread.open_decisions().map(|d| AgentDecision {
        decision: d.id(),
        thread: thread.id(),
        project: thread.project(),
        task: d.task(),
        kind: d.kind(),
        question: d.question().to_owned(),
        options: d.options().to_vec(),
        raised_at: d.raised_at(),
    })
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
        ApprovalAction, Attention, BotEngineCommand, BotName, BotStream, CommandId, DecisionAnswer,
        DecisionId, DecisionKind, EngineCommand, FirstTurn, InboxId, InboxSource, ItemId, ModelId,
        ModelSelection, PermissionMode, ProviderInstanceId, RecordedEvent, RequestDetails,
        RequestId, Sequence, TaskReport, ThreadCommand, ThreadEvent, ThreadOrigin, ThreadRole,
        ThreadSpec, ThreadStream, Tools, Usage, UserMessage, Withdraw,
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
        standing: ThreadStream,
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
                standing: ThreadStream::new(STANDING),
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

        fn stream(&mut self, thread: ThreadId) -> &mut ThreadStream {
            if thread == STANDING {
                &mut self.standing
            } else {
                &mut self.worker
            }
        }

        /// What `thread` decides for `command`, recorded.
        fn thread(&mut self, thread: ThreadId, command: &EngineCommand) {
            let events = self.stream(thread).decide_engine(command).unwrap();
            self.record(thread, events);
        }

        /// What `thread` decides for a client's `command`, recorded.
        fn client(&mut self, thread: ThreadId, command: &ThreadCommand) {
            let events = self.stream(thread).decide(command).unwrap();
            self.record(thread, events);
        }

        fn record(&mut self, thread: ThreadId, events: Vec<ThreadEvent>) {
            for event in events {
                let at = Timestamp(self.at + 400);
                let stream = self.stream(thread);
                stream.apply(&event, at).expect("fits");
                let version = stream.version().0;
                self.fold(Event::Thread { thread, event }, version);
            }
        }

        /// What the worker thread decides for `command`, recorded.
        fn worker(&mut self, command: &EngineCommand) {
            self.thread(WORKER, command);
        }

        /// What the standing thread decides for `command`, recorded.
        fn standing(&mut self, command: &EngineCommand) {
            self.thread(STANDING, command);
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
        let detail = log.shell.task_detail(&log.model, TASK).unwrap();
        assert_eq!(
            detail.outcome,
            Some(TaskResult::Done {
                summary: "Built.".to_owned()
            })
        );
        assert_eq!(detail.journal.len(), 1);
        assert!(
            log.shell
                .task_detail(&log.model, TaskId::from_u128(0x99))
                .is_none()
        );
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
        // The time is the worker's last event, to the millisecond.
        let snapshot = log.shell.snapshot();
        let thread = snapshot.thread(WORKER).unwrap();
        assert_eq!(last.updated_at, thread.last_activity_at);
        assert_eq!(snapshot.task(TASK), Some(last));
    }

    /// A worker running with a request open on it.
    fn working() -> (Log, TurnId) {
        let mut log = started_task();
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
        log.worker(&EngineCommand::CreateForBot {
            spec: spec(),
            role: ThreadRole::Worker {
                bot: BOT,
                task: TASK,
                parent: STANDING,
            },
            first: Some(first),
        });
        log.worker(&EngineCommand::StartTurn { turn });
        log.worker(&EngineCommand::ConfirmTurnStarted { turn });
        log.tasks();
        (log, turn)
    }

    #[test]
    fn a_workers_events_that_only_move_the_time_are_kept_but_not_sent() {
        let (mut log, turn) = working();
        let before = log.shell.snapshot().task(TASK).cloned().unwrap();

        log.worker(&EngineCommand::RecordUsage {
            turn,
            usage: Usage {
                input_tokens: 10,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                output_tokens: 2,
            },
        });
        assert_eq!(log.tasks(), [], "no client needs the time alone");
        let after = log.shell.snapshot().task(TASK).cloned().unwrap();
        assert!(
            after.updated_at > before.updated_at,
            "but a snapshot has it"
        );
        assert_eq!(
            TaskSummary {
                updated_at: before.updated_at,
                ..after.clone()
            },
            before
        );

        // The next change to anything else carries the time with it.
        log.worker(&EngineCommand::OpenRequest {
            turn,
            request: RequestId::from_u128(0x300),
            details: RequestDetails::Approval {
                action: ApprovalAction::Command,
                summary: "rm".to_owned(),
                options: Vec::new(),
            },
        });
        let [sent] = log.tasks().try_into().expect("one upsert");
        assert!(sent.needs_user && sent.updated_at > after.updated_at);
    }

    #[test]
    fn the_standing_threads_decisions_count_while_it_works_the_task() {
        let mut log = started_task();
        log.standing(&EngineCommand::CreateForBot {
            spec: spec(),
            role: ThreadRole::Standing { bot: BOT },
            first: None,
        });
        let (item, turn) = (InboxId::from_u128(0x400), TurnId::from_u128(0x401));
        log.standing(&EngineCommand::QueueInbox {
            item,
            source: InboxSource::Task { task: TASK },
            text: "A task.".to_owned(),
        });
        log.standing(&EngineCommand::DeliverInbox {
            item,
            turn,
            prompt: ItemId::from_u128(0x402),
        });
        log.standing(&EngineCommand::StartTurn { turn });
        log.standing(&EngineCommand::ConfirmTurnStarted { turn });
        log.tasks();

        let request = RequestId::from_u128(0x403);
        log.standing(&EngineCommand::OpenRequest {
            turn,
            request,
            details: RequestDetails::Approval {
                action: ApprovalAction::Command,
                summary: "git push".to_owned(),
                options: Vec::new(),
            },
        });
        let [asked] = log.tasks().try_into().expect("one upsert");
        assert_eq!((asked.open_decisions, asked.needs_user), (1, true));
        assert_eq!(log.shell.snapshot().decisions.len(), 1);

        log.standing(&EngineCommand::WithdrawRequest { request });
        let [settled] = log.tasks().try_into().expect("one upsert");
        assert_eq!((settled.open_decisions, settled.needs_user), (0, false));

        // A decision it has open once the task has ended is not the task's.
        log.standing(&EngineCommand::OpenRequest {
            turn,
            request: RequestId::from_u128(0x404),
            details: RequestDetails::Approval {
                action: ApprovalAction::Command,
                summary: "git push".to_owned(),
                options: Vec::new(),
            },
        });
        assert_eq!(log.tasks().len(), 1);
        log.bot(&BotEngineCommand::ReportTask {
            task: TASK,
            report: TaskReport::Done {
                summary: "Built.".to_owned(),
            },
        });
        let [ended] = log.tasks().try_into().expect("one upsert");
        assert_eq!((ended.phase, ended.needs_user), (TaskPhase::Done, false));
        assert_eq!(log.shell.snapshot().decisions.len(), 1, "still the user's");
    }
    fn standing_log() -> Log {
        let mut log = started_task();
        log.standing(&EngineCommand::CreateForBot {
            spec: spec(),
            role: ThreadRole::Standing { bot: BOT },
            first: None,
        });
        log.tasks();
        log
    }

    fn agent_changes(log: &mut Log) -> Vec<ShellChange> {
        std::mem::take(&mut log.changes)
            .into_iter()
            .filter(|c| {
                matches!(
                    c,
                    ShellChange::AgentDecisionOpened { .. }
                        | ShellChange::AgentDecisionClosed { .. }
                )
            })
            .collect()
    }

    const ASKED: DecisionId = DecisionId::from_u128(0xd1);

    fn ask(log: &mut Log, thread: ThreadId, task: Option<TaskId>) {
        log.thread(
            thread,
            &EngineCommand::RaiseDecision {
                decision: ASKED,
                kind: DecisionKind::Question,
                task,
                question: "Ship it?".to_owned(),
                options: vec!["yes".to_owned(), "no".to_owned()],
            },
        );
    }

    #[test]
    fn a_decision_an_agent_raised_is_queued_counted_and_leaves_when_answered() {
        let mut log = standing_log();
        ask(&mut log, STANDING, Some(TASK));
        let changes = agent_changes(&mut log);
        let [ShellChange::AgentDecisionOpened { decision }] = &changes[..] else {
            panic!("expected an opened decision: {changes:?}");
        };
        let decision = decision.clone();
        assert_eq!(
            (decision.decision, decision.thread, decision.task),
            (ASKED, STANDING, Some(TASK))
        );
        assert_eq!(decision.kind, DecisionKind::Question);
        assert_eq!(decision.options, ["yes", "no"]);
        let snapshot = log.shell.snapshot();
        assert_eq!(snapshot.agent_decisions, [decision]);
        assert_eq!(snapshot.thread(STANDING).unwrap().open_decisions, 1);
        let task = snapshot.task(TASK).unwrap();
        assert_eq!((task.open_decisions, task.needs_user), (1, true));

        log.client(
            STANDING,
            &ThreadCommand::AnswerDecision {
                decision: ASKED,
                answer: DecisionAnswer::Choose {
                    option: "yes".to_owned(),
                },
            },
        );
        assert_eq!(
            agent_changes(&mut log),
            [ShellChange::AgentDecisionClosed { decision: ASKED }]
        );
        let snapshot = log.shell.snapshot();
        assert_eq!(snapshot.agent_decisions, []);
        assert_eq!(snapshot.thread(STANDING).unwrap().open_decisions, 0);
        let task = snapshot.task(TASK).unwrap();
        assert_eq!((task.open_decisions, task.needs_user), (0, false));
    }

    #[test]
    fn a_question_that_names_no_task_is_queued_and_counts_for_no_task() {
        let mut log = standing_log();
        ask(&mut log, STANDING, None);
        assert_eq!(agent_changes(&mut log).len(), 1);
        let snapshot = log.shell.snapshot();
        assert_eq!(snapshot.thread(STANDING).unwrap().open_decisions, 1);
        assert_eq!(snapshot.task(TASK).unwrap().open_decisions, 0);
        assert_eq!(snapshot.agent_decisions[0].task, None);
    }

    #[test]
    fn a_workers_question_counts_for_its_task_and_goes_when_it_is_withdrawn() {
        let (mut log, _) = working();
        ask(&mut log, WORKER, Some(TASK));
        log.changes.clear();
        let snapshot = log.shell.snapshot();
        assert_eq!(snapshot.agent_decisions.len(), 1);
        assert_eq!(snapshot.thread(WORKER).unwrap().open_decisions, 1);
        assert_eq!(snapshot.task(TASK).unwrap().open_decisions, 1);

        log.thread(
            WORKER,
            &EngineCommand::WithdrawDecisions {
                scope: Withdraw::Task { task: TASK },
            },
        );
        assert!(matches!(
            agent_changes(&mut log)[..],
            [ShellChange::AgentDecisionClosed { decision }] if decision == ASKED
        ));
        let snapshot = log.shell.snapshot();
        assert_eq!(snapshot.agent_decisions, []);
        assert_eq!(snapshot.task(TASK).unwrap().open_decisions, 0);
    }

    #[test]
    fn an_attention_item_is_queued_with_its_cause_and_belongs_to_no_task() {
        let mut log = standing_log();
        log.standing(&EngineCommand::RaiseDecision {
            decision: ASKED,
            kind: DecisionKind::Attention {
                cause: Attention::MemoryUnreachable,
            },
            task: None,
            question: "Memory could not be reached.".to_owned(),
            options: Vec::new(),
        });
        let snapshot = log.shell.snapshot();
        let [item] = &snapshot.agent_decisions[..] else {
            panic!("one item");
        };
        assert_eq!(
            item.kind,
            DecisionKind::Attention {
                cause: Attention::MemoryUnreachable
            }
        );
        assert_eq!(snapshot.thread(STANDING).unwrap().open_decisions, 1);
        assert_eq!(snapshot.task(TASK).unwrap().open_decisions, 0);

        log.standing(&EngineCommand::WithdrawDecisions {
            scope: Withdraw::Attention {
                cause: Attention::MemoryUnreachable,
            },
        });
        assert_eq!(log.shell.snapshot().agent_decisions, []);
        assert_eq!(
            log.shell
                .snapshot()
                .thread(STANDING)
                .unwrap()
                .open_decisions,
            0
        );
    }

    #[test]
    fn a_note_on_a_task_is_a_journal_line_of_its_own_kind() {
        let mut log = started_task();
        log.bot(&BotEngineCommand::StartTask { task: TASK });
        let note = botd_domain::InboxId::from_u128(0x77);
        log.bot(&BotEngineCommand::StoreCapture {
            capture: note,
            text: "Mind the cache.".to_owned(),
            project: None,
        });
        log.bot(&BotEngineCommand::FileCapture {
            capture: note,
            filing: botd_domain::FileAs::Note {
                task: TASK,
                note: "Mind the cache.".to_owned(),
            },
        });
        let detail = log.shell.task_detail(&log.model, TASK).unwrap();
        let [line] = &detail.journal[..] else {
            panic!("one line");
        };
        assert_eq!(
            (line.kind, line.line.as_str()),
            (JournalKind::Note, "Mind the cache.")
        );
        assert_eq!(detail.summary.doing, None, "a note is not progress");
    }
}
