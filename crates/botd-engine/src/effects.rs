//! What committed thread events owe outside their stream, and the ids that
//! make carrying it out idempotent.
//!
//! An effect is recorded as a pending row in the same transaction as the
//! event that owes it. Its command id is derived from the source event, and
//! carrying it out ends with a batch committed under that id, which removes
//! the row. Doing it twice therefore commits once: the second commit finds
//! the receipt.
//!
//! Command ids are unique across streams, and turn and request ids are not:
//! clients mint turn ids per thread, and harnesses name requests per turn.
//! So every derived id names its thread as well as its source.

use botd_domain::{
    APPROVE, BotEvent, BotId, BotStream, CommandId, DecisionAnswer, DecisionId, Identity, InboxId,
    InboxSource, ItemId, Origin, RequestId, RequestResolution, StreamId, TaskId, ThreadEvent,
    ThreadId, ThreadRole, ThreadStream, TurnId,
};
use botd_store::{EffectKind, NewEffect, PendingEffect};
use serde_json::json;
use uuid::Uuid;

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d65_6e67_696e_6500_0000_0001);
const PAYLOAD_VERSION: u32 = 1;

/// A command id derived from `source` on `thread` for one purpose, such as
/// starting a turn or carrying out its interrupt. The same thread, source
/// and purpose always give the same id, a version 5 UUID: every id the
/// engine derives is one, and no client may use one ([`is_derived`]).
pub(crate) fn derived(purpose: &str, thread: ThreadId, source: Uuid) -> CommandId {
    let mut name = thread.as_uuid().as_bytes().to_vec();
    name.extend_from_slice(source.as_bytes());
    name.extend_from_slice(purpose.as_bytes());
    CommandId::from_uuid(Uuid::new_v5(&NAMESPACE, &name))
}

/// Whether `id` lies where the engine derives its own ids. A client id
/// there could take the id of an effect, or of a step the engine takes
/// again under the same id.
pub(crate) fn is_derived(id: CommandId) -> bool {
    id.as_uuid().get_version_num() == 5
}

/// The id of an inbox item a thread is handed for one purpose, from the
/// `source` that purpose names: a task, a bot, an effect, or the message a
/// thread sent in one turn. The same thread, purpose and source always give
/// the same item, so handing it over twice queues it once.
pub(crate) fn inbox_id(thread: ThreadId, purpose: &str, source: Uuid) -> InboxId {
    InboxId::from_uuid(derived(purpose, thread, source).as_uuid())
}

/// The kinds of effect a stream owes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// `TurnStarting`: open or reuse the session and start the turn.
    StartTurn,
    /// `InterruptRequested`: tell the harness to stop the turn.
    Interrupt,
    /// A request resolved with an answer: pass the answer on.
    Answer,
    /// `TurnFinishing`: capture the turn-end checkpoint and settle.
    Settle,
    /// `TurnSettled` on a bot's standing thread: record the turn in the
    /// bot's memory.
    Remember,
    /// `StandingThreadOpened` or `WorkerStarted` on a bot: create the thread,
    /// on the thread's own stream, as the bot's stream says it is made.
    OpenThread,
    /// `StandingThreadOpened` on a bot, for the thread it replaced: archive
    /// that thread.
    ArchiveStanding,
    /// `TaskSubmitted` or `CaptureStored` on a bot: put the task or the
    /// thought in the inbox of the bot's standing thread.
    InboxQueue,
    /// `TurnRunning` of a turn that delivers a task: the bot's stream
    /// records that its standing thread took the task up.
    TaskTaken,
    /// A local text task settled. Report its answer from the durable transcript.
    OwnerTaskResult,
    /// `TurnSettled` on a worker thread: tell the thread that started it
    /// what the worker's turn came to.
    WorkerResult,
    /// A task ended on a bot: stop the turns of a worker thread it started.
    WorkerStop,
    /// A task ended on a bot: its standing thread takes back the questions
    /// it asked the person about the task.
    WithdrawTask,
    /// `CaptureFiled` on a bot: its standing thread takes back the item that
    /// said the capture was not filed.
    WithdrawCapture,
    /// `TurnSettled` of a turn that carried a capture: if the bot has not
    /// filed it, the standing thread raises an item that says so. The turn
    /// is the subject, so a capture read in two turns is checked twice.
    CaptureCheck,
    /// `DecisionAnswered` approving a held step: do the step, and tell the
    /// thread what came of it.
    Release,
    /// `TaskHandedOff` on a bot: the other bot receives the task.
    HandOff,
    /// A task another bot handed over ended: the bot that handed it over
    /// is told how.
    HandBack,
    /// `HandedOffEnded` on a bot: its standing thread reads how the task it
    /// handed over ended.
    HandedReport,
    /// A task ended on a bot that other open tasks come after: its standing
    /// thread reads which may start or finish now, or wait on a task that
    /// will never be done.
    OrderReport,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::StartTurn => "harness.start_turn",
            Self::Interrupt => "harness.interrupt",
            Self::Answer => "harness.answer",
            Self::Settle => "turn.settle",
            Self::Remember => "memory.remember",
            Self::OpenThread => "thread.open",
            Self::ArchiveStanding => "thread.archive",
            Self::InboxQueue => "inbox.queue",
            Self::TaskTaken => "task.taken",
            Self::OwnerTaskResult => "task.owner_result",
            Self::WorkerResult => "worker.result",
            Self::WorkerStop => "worker.stop",
            Self::WithdrawTask => "decision.withdraw_task",
            Self::WithdrawCapture => "decision.withdraw_capture",
            Self::CaptureCheck => "capture.check",
            Self::Release => "gate.release",
            Self::HandOff => "bot.hand_off",
            Self::HandBack => "bot.hand_back",
            Self::HandedReport => "inbox.handed",
            Self::OrderReport => "inbox.order",
        }
    }

    /// Reads a stored kind. Effects stored before harnesses were named
    /// carry `provider.` where these carry `harness.`.
    fn from_name(name: &str) -> Option<Self> {
        let name = match name.strip_prefix("provider.") {
            Some(rest) => format!("harness.{rest}"),
            None => name.to_owned(),
        };
        [
            Self::StartTurn,
            Self::Interrupt,
            Self::Answer,
            Self::Settle,
            Self::Remember,
            Self::OpenThread,
            Self::ArchiveStanding,
            Self::InboxQueue,
            Self::TaskTaken,
            Self::OwnerTaskResult,
            Self::WorkerResult,
            Self::WorkerStop,
            Self::WithdrawTask,
            Self::WithdrawCapture,
            Self::CaptureCheck,
            Self::Release,
            Self::HandOff,
            Self::HandBack,
            Self::HandedReport,
            Self::OrderReport,
        ]
        .into_iter()
        .find(|k| k.name() == name)
    }
}

/// What an effect acts on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Subject {
    Turn(TurnId),
    Request(RequestId),
    /// The bot whose thread opens or is replaced.
    Bot(BotId),
    /// A task of the bot the effect's thread belongs to.
    Task(TaskId),
    /// A capture of the bot the effect's thread belongs to.
    Capture(InboxId),
    /// A decision of the effect's thread.
    Decision(DecisionId),
    /// The turn of a worker thread that came to an end.
    Worker {
        thread: ThreadId,
        turn: TurnId,
    },
}

/// Who the batch that owes effects is by, for the origin each effect gets.
pub(crate) struct Acting<'a> {
    pub(crate) identity: &'a Identity,
    /// The origin of the batch that owes them.
    pub(crate) origin: &'a Origin,
}

impl Acting<'_> {
    /// What a message or a hand-off the effect carries from one stream to
    /// another is by: whoever sent it, so the stream it reaches sees who.
    pub(crate) fn sent(&self) -> Origin {
        self.origin.clone()
    }

    /// What anything else the batch owes is by: the daemon, doing it for
    /// whom the batch's work acts for.
    pub(crate) fn daemon(&self) -> Origin {
        self.identity.daemon_origin(&self.origin.chain())
    }

    /// An effect the daemon carries out for the batch's chain.
    pub(crate) fn effect(&self, target: ThreadId, kind: Kind, subject: Subject) -> Effect {
        Effect::new(target, kind, subject, self.daemon())
    }

    /// An effect that carries what the batch's author sent.
    pub(crate) fn relayed(&self, target: ThreadId, kind: Kind, subject: Subject) -> Effect {
        Effect::new(target, kind, subject, self.sent())
    }
}

/// One owed effect.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Effect {
    pub(crate) id: CommandId,
    /// The thread whose actor carries the effect out.
    pub(crate) target: ThreadId,
    pub(crate) kind: Kind,
    pub(crate) subject: Subject,
    /// What carrying the effect out is by. It is kept with the effect, so
    /// work that resumes after a restart acts for the same people.
    pub(crate) origin: Origin,
}

impl Effect {
    pub(crate) fn new(target: ThreadId, kind: Kind, subject: Subject, origin: Origin) -> Self {
        let source = match subject {
            Subject::Turn(t) => t.as_uuid(),
            Subject::Request(r) => r.as_uuid(),
            Subject::Bot(b) => b.as_uuid(),
            Subject::Task(t) => t.as_uuid(),
            Subject::Capture(c) => c.as_uuid(),
            Subject::Decision(d) => d.as_uuid(),
            // A turn id is the worker's own, so the thread names it.
            Subject::Worker { thread, turn } => derived("worker", thread, turn.as_uuid()).as_uuid(),
        };
        Self {
            id: derived(kind.name(), target, source),
            target,
            kind,
            subject,
            origin,
        }
    }

    pub(crate) fn to_new(&self) -> NewEffect {
        let payload = match self.subject {
            Subject::Turn(t) => json!({ "turn": t.to_string() }),
            Subject::Request(r) => json!({ "request": r.to_string() }),
            Subject::Bot(b) => json!({ "bot": b.to_string() }),
            Subject::Task(t) => json!({ "task": t.to_string() }),
            Subject::Capture(c) => json!({ "capture": c.to_string() }),
            Subject::Decision(d) => json!({ "decision": d.to_string() }),
            Subject::Worker { thread, turn } => {
                json!({ "thread": thread.to_string(), "turn": turn.to_string() })
            }
        };
        NewEffect {
            command: self.id,
            target: StreamId::Thread(self.target),
            kind: EffectKind(self.kind.name().to_owned()),
            schema_version: PAYLOAD_VERSION,
            payload,
            origin: self.origin.clone(),
        }
    }

    /// Reads a stored effect back. `None` for a kind this build does not know.
    /// An effect stored before origins existed acts for `owed_before`.
    pub(crate) fn from_pending(pending: &PendingEffect, owed_before: &Origin) -> Option<Self> {
        if pending.origin_unreadable {
            return None;
        }
        let StreamId::Thread(thread) = pending.target else {
            return None;
        };
        let kind = Kind::from_name(&pending.kind.0)?;
        let field = |name: &str| pending.payload.get(name)?.as_str()?.parse::<Uuid>().ok();
        // The payload names the subject by the key `to_new` wrote. The id
        // check below is what ties the subject to the kind.
        let subject = if let (Some(thread), Some(turn)) = (field("thread"), field("turn")) {
            Subject::Worker {
                thread: ThreadId::from_uuid(thread),
                turn: TurnId::from_uuid(turn),
            }
        } else if let Some(turn) = field("turn") {
            Subject::Turn(TurnId::from_uuid(turn))
        } else if let Some(request) = field("request") {
            Subject::Request(RequestId::from_uuid(request))
        } else if let Some(bot) = field("bot") {
            Subject::Bot(BotId::from_uuid(bot))
        } else if let Some(task) = field("task") {
            Subject::Task(TaskId::from_uuid(task))
        } else if let Some(decision) = field("decision") {
            Subject::Decision(DecisionId::from_uuid(decision))
        } else {
            Subject::Capture(InboxId::from_uuid(field("capture")?))
        };
        let origin = pending
            .origin
            .clone()
            .unwrap_or_else(|| owed_before.clone());
        let effect = Self::new(thread, kind, subject, origin);
        (effect.id == pending.command).then_some(effect)
    }
}

/// The effects a batch of events owes, decided against the stream as it
/// stood before them.
///
/// A turn that finishes and settles in the same batch, as recovery does it,
/// owes no settle. A turn that settles on a bot's standing thread owes its
/// memory, and, when it delivered a capture, a look at whether the bot filed
/// it. One that settles on a worker thread owes its result to the thread that
/// started it. A turn that delivers a task owes the task's phase once it runs.
pub(crate) fn owed(
    thread: ThreadId,
    role: ThreadRole,
    before: &ThreadStream,
    events: &[ThreadEvent],
    acting: &Acting<'_>,
) -> Vec<Effect> {
    let settled_here = |turn: &TurnId| {
        events
            .iter()
            .any(|e| matches!(e, ThreadEvent::TurnSettled { turn: t, .. } if t == turn))
    };
    // What a turn of this thread delivers, if it delivers an inbox item.
    let carried = |turn: &TurnId| before.thread()?.carried_source(*turn);
    let mut owed = Vec::new();
    for event in events {
        match event {
            ThreadEvent::TurnStarting { turn, .. } => {
                owed.push(acting.effect(thread, Kind::StartTurn, Subject::Turn(*turn)));
            }
            ThreadEvent::InterruptRequested { turn } => {
                owed.push(acting.effect(thread, Kind::Interrupt, Subject::Turn(*turn)));
            }
            ThreadEvent::RequestResolved {
                request,
                resolution: RequestResolution::Answered { .. },
                ..
            } => owed.push(acting.effect(thread, Kind::Answer, Subject::Request(*request))),
            ThreadEvent::TurnFinishing { turn, .. } if !settled_here(turn) => {
                owed.push(acting.effect(thread, Kind::Settle, Subject::Turn(*turn)));
            }
            ThreadEvent::DecisionAnswered {
                decision,
                answer: DecisionAnswer::Choose { option },
            } if option == APPROVE
                && before
                    .thread()
                    .and_then(|t| t.decision(*decision))
                    .is_some_and(|d| d.gate().is_some()) =>
            {
                owed.push(acting.effect(thread, Kind::Release, Subject::Decision(*decision)));
            }
            ThreadEvent::TurnRunning { turn } => {
                if let Some(InboxSource::Task { task }) = carried(turn) {
                    owed.push(acting.effect(thread, Kind::TaskTaken, Subject::Task(task)));
                }
            }
            ThreadEvent::TurnSettled { turn, .. } => match role {
                ThreadRole::Standing { .. } => {
                    owed.push(acting.effect(thread, Kind::Remember, Subject::Turn(*turn)));
                    if matches!(carried(turn), Some(InboxSource::Capture { .. })) {
                        owed.push(acting.effect(thread, Kind::CaptureCheck, Subject::Turn(*turn)));
                    }
                }
                ThreadRole::Worker { parent, .. } => owed.push(Effect::new(
                    parent,
                    Kind::WorkerResult,
                    Subject::Worker {
                        thread,
                        turn: *turn,
                    },
                    acting.sent(),
                )),
                ThreadRole::Session | ThreadRole::Unknown => {}
            },
            _ => {}
        }
    }
    owed
}

/// The stored rows for `effects`.
pub(crate) fn rows(effects: &[Effect]) -> Vec<NewEffect> {
    effects.iter().map(Effect::to_new).collect()
}

/// The ids of the turn and the message that deliver an inbox item for the
/// `attempt`th time. They come from the item and the attempt, so a delivery
/// that is decided twice queues one turn, and a second attempt after a
/// failed first queues another.
pub(crate) fn delivery(
    thread: ThreadId,
    item: botd_domain::InboxId,
    attempt: u32,
) -> (CommandId, TurnId, ItemId) {
    let mut name = item.as_uuid().as_bytes().to_vec();
    name.extend_from_slice(&attempt.to_le_bytes());
    let source = Uuid::new_v5(&NAMESPACE, &name);
    (
        derived("inbox.deliver", thread, source),
        TurnId::from_uuid(derived("inbox.turn", thread, source).as_uuid()),
        ItemId::from_uuid(derived("inbox.prompt", thread, source).as_uuid()),
    )
}

/// The effects the events of a bot's stream owe, decided against the stream
/// as it stood before them: a new standing thread or a worker is created on
/// its own stream, the thread a new standing thread replaced is archived, a
/// task or capture filed is put in the standing thread's inbox, a capture
/// that was filed no longer needs attention, and a worker whose task ended
/// is stopped, as are the questions the standing thread asked about it.
pub(crate) fn bot_owed(
    before: &BotStream,
    events: &[BotEvent],
    acting: &Acting<'_>,
) -> Vec<Effect> {
    let bot = before.id();
    let mut standing = before.bot().and_then(|b| b.standing()).map(|s| s.thread);
    let workers_of = |task: TaskId| {
        before
            .bot()
            .and_then(|b| b.task(task))
            .map(|t| t.workers().iter().map(|w| w.thread).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let mut owed = Vec::new();
    for event in events {
        match event {
            BotEvent::StandingThreadOpened { thread, .. } => {
                owed.push(acting.effect(*thread, Kind::OpenThread, Subject::Bot(bot)));
                if let Some(old) = standing.replace(*thread) {
                    owed.push(acting.effect(old, Kind::ArchiveStanding, Subject::Bot(bot)));
                }
            }
            BotEvent::WorkerStarted { thread, .. } => {
                owed.push(acting.effect(*thread, Kind::OpenThread, Subject::Bot(bot)));
            }
            BotEvent::TaskSubmitted { task, .. } | BotEvent::TaskReceived { task, .. } => {
                if let Some(thread) = standing {
                    owed.push(acting.relayed(thread, Kind::InboxQueue, Subject::Task(*task)));
                }
            }
            BotEvent::TaskHandedOff { handed, .. } => {
                if let Some(thread) = standing {
                    owed.push(acting.relayed(thread, Kind::HandOff, Subject::Task(*handed)));
                }
            }
            BotEvent::HandedOffEnded { handed, .. } => {
                if let Some(thread) = standing {
                    owed.push(acting.relayed(thread, Kind::HandedReport, Subject::Task(*handed)));
                }
            }
            BotEvent::CaptureStored { capture, .. } => {
                if let Some(thread) = standing {
                    owed.push(acting.relayed(thread, Kind::InboxQueue, Subject::Capture(*capture)));
                }
            }
            BotEvent::CaptureFiled { capture, .. } => {
                if let Some(thread) = standing {
                    owed.push(acting.effect(
                        thread,
                        Kind::WithdrawCapture,
                        Subject::Capture(*capture),
                    ));
                }
            }
            BotEvent::TaskFinished { task, .. } | BotEvent::TaskCancelled { task } => {
                let handed_over = before
                    .bot()
                    .and_then(|b| b.task(*task))
                    .is_some_and(|t| t.handed_from().is_some() && t.phase().is_open());
                if let (Some(thread), true) = (standing, handed_over) {
                    owed.push(acting.relayed(thread, Kind::HandBack, Subject::Task(*task)));
                }
                if let Some(thread) = standing {
                    owed.push(acting.effect(thread, Kind::WithdrawTask, Subject::Task(*task)));
                }
                let waited_on = before.bot().is_some_and(|b| !b.before(*task).is_empty());
                if let (Some(thread), true) = (standing, waited_on) {
                    owed.push(acting.effect(thread, Kind::OrderReport, Subject::Task(*task)));
                }
                owed.extend(
                    workers_of(*task).into_iter().map(|worker| {
                        acting.effect(worker, Kind::WorkerStop, Subject::Task(*task))
                    }),
                );
            }
            _ => {}
        }
    }
    owed
}
