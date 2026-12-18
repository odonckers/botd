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
//! clients mint turn ids per thread, and providers name requests per turn.
//! So every derived id names its thread as well as its source.

use botd_domain::{
    BotEvent, BotId, BotStream, CommandId, RequestId, RequestResolution, StreamId, ThreadEvent,
    ThreadId, ThreadRole, TurnId,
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

/// The kinds of effect a stream owes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// `TurnStarting`: open or reuse the session and start the turn.
    StartTurn,
    /// `InterruptRequested`: tell the provider to stop the turn.
    Interrupt,
    /// A request resolved with an answer: pass the answer on.
    Answer,
    /// `TurnFinishing`: capture the turn-end checkpoint and settle.
    Settle,
    /// `TurnSettled` on a bot's thread: record the turn in the bot's memory.
    Remember,
    /// `StandingThreadOpened` on a bot: create the thread, on the thread's
    /// own stream, as the bot's stream says it is made.
    OpenStanding,
    /// `StandingThreadOpened` on a bot, for the thread it replaced: archive
    /// that thread.
    ArchiveStanding,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::StartTurn => "provider.start_turn",
            Self::Interrupt => "provider.interrupt",
            Self::Answer => "provider.answer",
            Self::Settle => "turn.settle",
            Self::Remember => "memory.remember",
            Self::OpenStanding => "thread.open",
            Self::ArchiveStanding => "thread.archive",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [
            Self::StartTurn,
            Self::Interrupt,
            Self::Answer,
            Self::Settle,
            Self::Remember,
            Self::OpenStanding,
            Self::ArchiveStanding,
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
    /// The bot whose standing thread opens or is replaced.
    Bot(BotId),
}

/// One owed effect.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Effect {
    pub(crate) id: CommandId,
    pub(crate) kind: Kind,
    pub(crate) subject: Subject,
}

impl Effect {
    fn new(thread: ThreadId, kind: Kind, subject: Subject) -> Self {
        let source = match subject {
            Subject::Turn(t) => t.as_uuid(),
            Subject::Request(r) => r.as_uuid(),
            Subject::Bot(b) => b.as_uuid(),
        };
        Self {
            id: derived(kind.name(), thread, source),
            kind,
            subject,
        }
    }

    fn to_new(self, thread: ThreadId) -> NewEffect {
        let payload = match self.subject {
            Subject::Turn(t) => json!({ "turn": t.to_string() }),
            Subject::Request(r) => json!({ "request": r.to_string() }),
            Subject::Bot(b) => json!({ "bot": b.to_string() }),
        };
        NewEffect {
            command: self.id,
            target: StreamId::Thread(thread),
            kind: EffectKind(self.kind.name().to_owned()),
            schema_version: PAYLOAD_VERSION,
            payload,
        }
    }

    /// Reads a stored effect back. `None` for a kind this build does not know.
    pub(crate) fn from_pending(pending: &PendingEffect) -> Option<Self> {
        let StreamId::Thread(thread) = pending.target else {
            return None;
        };
        let kind = Kind::from_name(&pending.kind.0)?;
        let field = |name: &str| pending.payload.get(name)?.as_str()?.parse::<Uuid>().ok();
        let subject = match kind {
            Kind::Answer => Subject::Request(RequestId::from_uuid(field("request")?)),
            Kind::OpenStanding | Kind::ArchiveStanding => {
                Subject::Bot(BotId::from_uuid(field("bot")?))
            }
            _ => Subject::Turn(TurnId::from_uuid(field("turn")?)),
        };
        let effect = Self::new(thread, kind, subject);
        (effect.id == pending.command).then_some(effect)
    }
}

/// The effects a batch of events owes.
///
/// A turn that finishes and settles in the same batch, as recovery does it,
/// owes no settle. A turn that settles on a bot's thread owes its memory.
pub(crate) fn owed(thread: ThreadId, role: ThreadRole, events: &[ThreadEvent]) -> Vec<Effect> {
    let settled_here = |turn: &TurnId| {
        events
            .iter()
            .any(|e| matches!(e, ThreadEvent::TurnSettled { turn: t, .. } if t == turn))
    };
    events
        .iter()
        .filter_map(|event| match event {
            ThreadEvent::TurnStarting { turn, .. } => {
                Some(Effect::new(thread, Kind::StartTurn, Subject::Turn(*turn)))
            }
            ThreadEvent::InterruptRequested { turn } => {
                Some(Effect::new(thread, Kind::Interrupt, Subject::Turn(*turn)))
            }
            ThreadEvent::RequestResolved {
                request,
                resolution: RequestResolution::Answered { .. },
                ..
            } => Some(Effect::new(
                thread,
                Kind::Answer,
                Subject::Request(*request),
            )),
            ThreadEvent::TurnFinishing { turn, .. } if !settled_here(turn) => {
                Some(Effect::new(thread, Kind::Settle, Subject::Turn(*turn)))
            }
            ThreadEvent::TurnSettled { turn, .. } if role.bot().is_some() => {
                Some(Effect::new(thread, Kind::Remember, Subject::Turn(*turn)))
            }
            _ => None,
        })
        .collect()
}

/// The stored rows for `effects`.
pub(crate) fn rows(thread: ThreadId, effects: &[Effect]) -> Vec<NewEffect> {
    effects.iter().map(|e| e.to_new(thread)).collect()
}

/// The effects the events of a bot's stream owe: a new standing thread is
/// created on its own stream, and the one it replaced is archived.
pub(crate) fn bot_owed(before: &BotStream, events: &[BotEvent]) -> Vec<NewEffect> {
    let bot = before.id();
    let mut standing = before.bot().and_then(|b| b.standing()).map(|s| s.thread);
    let mut owed = Vec::new();
    for event in events {
        let BotEvent::StandingThreadOpened { thread, .. } = event else {
            continue;
        };
        let effect = Effect::new(*thread, Kind::OpenStanding, Subject::Bot(bot));
        owed.push(effect.to_new(*thread));
        if let Some(old) = standing.replace(*thread) {
            let effect = Effect::new(old, Kind::ArchiveStanding, Subject::Bot(bot));
            owed.push(effect.to_new(old));
        }
    }
    owed
}
