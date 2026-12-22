//! The shell read model, folded from streams the way the hub folds them.

use std::collections::BTreeMap;

use botd_domain::{
    ApprovalAction, Attention, BotEngineCommand, BotName, BotStream, CommandId, DecisionAnswer,
    DecisionId, DecisionKind, EngineCommand, FirstTurn, Hops, InboxId, InboxSource, ItemId,
    JournalKind, ModelId, ModelSelection, PermissionMode, ProfileId, Raise, RecordedEvent,
    RequestDetails, RequestId, Sequence, TaskReport, ThreadCommand, ThreadEvent, ThreadOrigin,
    ThreadRole, ThreadSpec, ThreadStream, Tools, Usage, UserMessage, Withdraw,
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
    /// The tasks the events moved into `done` or `failed`.
    ended: Vec<TaskSummary>,
}

fn spec() -> ThreadSpec {
    ThreadSpec {
        project: ProjectId::from_u128(1),
        title: "t".to_owned(),
        profile: ProfileId("fake".to_owned()),
        model: ModelSelection {
            model: ModelId("m".to_owned()),
            options: BTreeMap::new(),
        },
        permission_mode: PermissionMode::Auto,
        tools: Tools::all(),
        origin: ThreadOrigin::Session,
        ..ThreadSpec::for_test()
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
            ended: Vec::new(),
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
            origin: None,
            event,
        };
        self.model.apply(&recorded);
        let update = self
            .shell
            .update(&self.model, &recorded.event, recorded.recorded_at);
        self.changes.extend(update.changes);
        self.ended.extend(update.ended);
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
        after: Vec::new(),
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
fn a_task_that_ends_is_reported_once_with_the_phase_it_ended_in() {
    let mut log = started_task();
    assert_eq!(log.ended.len(), 0);
    log.bot(&BotEngineCommand::ReportTask {
        task: TASK,
        report: TaskReport::Status {
            line: "Reading.".to_owned(),
        },
    });
    assert_eq!(log.ended.len(), 0);
    log.bot(&BotEngineCommand::ReportTask {
        task: TASK,
        report: TaskReport::Done {
            summary: "Built.".to_owned(),
        },
    });
    let ended: Vec<_> = log.ended.iter().map(|t| (t.id, t.phase)).collect();
    assert_eq!(ended, [(TASK, TaskPhase::Done)]);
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
        hops: Hops::ZERO,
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
        hops: Hops::ZERO,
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
            after: Vec::new(),
            waiting_on: Vec::new(),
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
        hops: Hops::ZERO,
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
                ShellChange::AgentDecisionOpened { .. } | ShellChange::AgentDecisionClosed { .. }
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
            question: "Ship it?".to_owned(),
            raise: Raise::Question {
                task,
                options: vec!["yes".to_owned(), "no".to_owned()],
            },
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
fn a_finished_task_counts_none_of_its_workers_questions_while_they_are_still_queued() {
    let (mut log, _) = working();
    ask(&mut log, WORKER, Some(TASK));
    log.tasks();
    log.bot(&BotEngineCommand::ReportTask {
        task: TASK,
        report: TaskReport::Done {
            summary: "Built.".to_owned(),
        },
    });
    let [ended] = log.tasks().try_into().expect("one upsert");
    assert_eq!((ended.open_decisions, ended.needs_user), (0, false));
    let snapshot = log.shell.snapshot();
    assert_eq!(snapshot.agent_decisions.len(), 1, "taken back by an effect");
    assert_eq!(snapshot.agent_decisions[0].task, Some(TASK));
}

#[test]
fn an_attention_item_is_queued_with_its_cause_and_belongs_to_no_task() {
    let mut log = standing_log();
    log.standing(&EngineCommand::RaiseDecision {
        decision: ASKED,
        question: "Memory could not be reached.".to_owned(),
        raise: Raise::Attention {
            cause: Attention::MemoryUnreachable,
        },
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

#[test]
fn a_foreign_submission_is_not_a_local_summary_or_task_detail() {
    use botd_domain::{Address, BotEvent, DaemonName, Identity};
    let mut log = started_task();
    let peer_task = TaskId::from_u128(0x7b);
    let sender = DaemonName::new("mac").unwrap();
    let local = Identity::new(DaemonName::new("nas").unwrap(), "owner");
    let record = RecordedEvent {
        sequence: Sequence(log.sequence + 1),
        version: log.bot.version().next(),
        command: CommandId::from_u128(42),
        recorded_at: Timestamp(log.at + 1),
        origin: Some(local.daemon_origin(&[
            Address::new("ana", &sender).unwrap(),
            Address::new("reviewer", &sender).unwrap(),
        ])),
        event: Event::Bot {
            bot: BOT,
            event: BotEvent::TaskSubmitted {
                task: peer_task,
                title: "private".to_owned(),
                brief: "peer work".to_owned(),
                project: None,
            },
        },
    };
    assert_eq!(log.model.apply(&record), botd_domain::ApplyOutcome::Applied);
    let update = log
        .shell
        .update(&log.model, &record.event, record.recorded_at);
    assert_eq!(update.changes.len(), 0);
    assert_eq!(log.shell.snapshot().tasks.len(), 1);
    assert!(log.shell.task_detail(&log.model, TASK).is_some());
    assert!(log.shell.task_detail(&log.model, peer_task).is_none());
}

#[test]
fn identical_status_reports_in_the_same_millisecond_both_reach_the_shell() {
    let mut log = started_task();
    log.bot(&BotEngineCommand::StartTask { task: TASK });
    let report = BotEngineCommand::ReportTask {
        task: TASK,
        report: TaskReport::Status {
            line: "Reading.".to_owned(),
        },
    };
    log.bot(&report);
    let first = log.tasks().pop().unwrap();
    // Log::fold normally advances the test clock by 400 ms.
    log.at -= 400;
    log.bot(&report);
    let second = log.tasks();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].updated_at, first.updated_at);
    assert_eq!(second[0].journal_len, first.journal_len + 1);
    assert_ne!(second[0], first);
}
