//! What a thread owes the person's queue: the thoughts handed to its bot,
//! the questions it asked about a task, and the items botd raises when
//! something needs the person to act.

use uuid::Uuid;

use botd_domain::{
    Attention, DecisionId, DecisionKind, EngineCommand, InboxId, InboxSource, TurnId, Withdraw,
};

use super::{Actor, Fatal, Handout};
use crate::bots;
use crate::effects::{self, Effect, Kind, Subject};

/// What a bot's thread says when its memory server could not be reached.
const MEMORY_UNREACHABLE: &str = "The memory server could not be reached, so this bot ran a turn \
     without its memory. This goes when the server answers again.";

/// The most characters of a thought the item about it repeats.
const THOUGHT_SHOWN: usize = 200;

impl Actor {
    /// What carrying out `effect` takes, for the effects that put a thought
    /// in this thread's inbox and the ones that settle its decisions. `None`
    /// when the effect no longer applies.
    pub(super) async fn decision_effect(&self, effect: Effect) -> Result<Option<Handout>, Fatal> {
        let command = match (effect.kind, effect.subject) {
            (Kind::InboxQueue, Subject::Capture(capture)) => self.queueing_capture(capture).await?,
            (Kind::CaptureCheck, Subject::Turn(turn)) => self.checking(turn).await?,
            (Kind::WithdrawTask, Subject::Task(task)) => Some(EngineCommand::WithdrawDecisions {
                scope: Withdraw::Task { task },
            }),
            (Kind::WithdrawCapture, Subject::Capture(capture)) => {
                Some(EngineCommand::WithdrawDecisions {
                    scope: Withdraw::Attention {
                        cause: Attention::CaptureUnfiled { capture },
                    },
                })
            }
            _ => None,
        };
        Ok(command.map(|command| Handout::Facts(vec![command])))
    }

    /// The command that puts a capture in this thread's inbox, or `None`
    /// when the bot filed it, or it belongs to another thread's inbox.
    async fn queueing_capture(&self, capture: InboxId) -> Result<Option<EngineCommand>, Fatal> {
        let Some(bot) = self.role().standing_bot() else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        let Some(record) = state.bot() else {
            return Ok(None);
        };
        let ours = record.standing().is_some_and(|s| s.thread == self.id);
        Ok(record
            .capture(capture)
            .filter(|c| ours && c.filed().is_none())
            .map(|c| bots::capture_item(self.id, record, c)))
    }

    /// The command that raises an attention item for the thought `turn`
    /// delivered, when the bot read it and has not filed it. A turn that
    /// delivered none, or a thought that is filed, needs nothing.
    async fn checking(&self, turn: TurnId) -> Result<Option<EngineCommand>, Fatal> {
        let Some(bot) = self.role().standing_bot() else {
            return Ok(None);
        };
        let Some(thread) = self.state.thread() else {
            return Ok(None);
        };
        let carried = thread
            .turn(turn)
            .and_then(botd_domain::Turn::carries)
            .and_then(|item| thread.inbox_entry(item))
            .map(botd_domain::InboxEntry::source);
        let Some(InboxSource::Capture { capture }) = carried else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        let Some(record) = state.bot() else {
            return Ok(None);
        };
        let ours = record.standing().is_some_and(|s| s.thread == self.id);
        Ok(record
            .capture(capture)
            .filter(|c| ours && c.filed().is_none())
            .map(|c| EngineCommand::RaiseDecision {
                decision: DecisionId::from_uuid(
                    effects::derived("capture.unfiled", self.id, capture.as_uuid()).as_uuid(),
                ),
                kind: DecisionKind::Attention {
                    cause: Attention::CaptureUnfiled { capture },
                },
                task: None,
                question: format!(
                    "{} read a thought you handed it and has not filed it: \"{}\"",
                    record.name(),
                    bots::clip(c.text().lines().next().unwrap_or(""), THOUGHT_SHOWN)
                ),
                options: Vec::new(),
            }))
    }

    /// Raises the item that says the memory server could not be reached,
    /// once while the cause stands. A fact the actor sees once and records
    /// at once, so the item has an id of its own each time it is raised.
    pub(super) async fn memory_missing(&mut self) -> Result<(), Fatal> {
        let command = EngineCommand::RaiseDecision {
            decision: DecisionId::from_uuid(Uuid::now_v7()),
            kind: DecisionKind::Attention {
                cause: Attention::MemoryUnreachable,
            },
            task: None,
            question: MEMORY_UNREACHABLE.to_owned(),
            options: Vec::new(),
        };
        self.record(&command).await
    }

    /// Takes the memory item back: the server answered. Does nothing when
    /// none is open.
    pub(super) async fn memory_reached(&mut self) -> Result<(), Fatal> {
        let open = self.state.thread().is_some_and(|t| {
            t.open_decisions()
                .any(|d| d.kind().attention() == Some(Attention::MemoryUnreachable))
        });
        if !open {
            return Ok(());
        }
        let command = EngineCommand::WithdrawDecisions {
            scope: Withdraw::Attention {
                cause: Attention::MemoryUnreachable,
            },
        };
        self.record(&command).await
    }
}
