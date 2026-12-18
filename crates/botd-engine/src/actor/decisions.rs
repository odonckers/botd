//! What a thread owes the person's queue: the thoughts handed to its bot,
//! the questions it asked about a task, and the items botd raises when
//! something needs the person to act.

use botd_domain::{
    Attention, Bot, BotId, DecisionId, DecisionKind, EngineCommand, InboxSource, Raise, Rejection,
    TaskPhase, TurnId,
};

use super::{Actor, Fatal, Handout};
use crate::effects::{self, Subject};
use crate::{bots, captures};

/// The most characters of a thought the item about it repeats.
const THOUGHT_SHOWN: usize = 200;

impl Actor {
    /// The bot this thread is the standing thread of, as its stream says it
    /// is now. `None` when the thread is not its standing thread, as when a
    /// newer one took its place, or the bot is gone.
    pub(super) async fn own_bot(&self) -> Result<Option<Bot>, Fatal> {
        let Some(bot) = self.role().standing_bot() else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        Ok(state.bot().filter(|b| b.is_standing(self.id)).cloned())
    }

    /// The command that puts a task or a thought in this thread's inbox, or
    /// `None` when it was taken, ended, filed, queued already, or belongs
    /// to another thread's inbox.
    pub(super) async fn queueing(&self, about: Subject) -> Result<Option<EngineCommand>, Fatal> {
        let Some(bot) = self.own_bot().await? else {
            return Ok(None);
        };
        let command = match about {
            Subject::Task(task) => bot
                .task(task)
                .filter(|t| t.phase() == TaskPhase::Queued)
                .map(|t| {
                    let mut item = bots::task_item(self.id, t);
                    if let (Some(origin), EngineCommand::QueueInbox { text, .. }) =
                        (t.origin(), &mut item)
                    {
                        let from = self.shared.bots.decl(origin.bot).map_or_else(
                            || "another bot".to_owned(),
                            |d| format!("bot {}", d.name),
                        );
                        *text = format!(
                            "Handed to you by {from} (step {} of a chain of steps between \
                             bots). It is told how this ends.\n\n{text}",
                            t.hops()
                        );
                    }
                    item
                }),
            Subject::Capture(capture) => self
                .state
                .thread()
                .and_then(|thread| captures::queue_capture(thread, &bot, capture)),
            _ => None,
        };
        Ok(command)
    }

    /// The command that raises an attention item for the thought `turn`
    /// delivered, when the bot read it and has not filed it. A turn that
    /// delivered none, or a thought that is filed, needs nothing.
    pub(super) async fn checking(&self, turn: TurnId) -> Result<Option<EngineCommand>, Fatal> {
        let Some(InboxSource::Capture { capture }) =
            self.state.thread().and_then(|t| t.carried_source(turn))
        else {
            return Ok(None);
        };
        let Some(bot) = self.own_bot().await? else {
            return Ok(None);
        };
        Ok(bot
            .capture(capture)
            .filter(|c| c.filed().is_none())
            .map(|c| EngineCommand::RaiseDecision {
                decision: DecisionId::from_uuid(
                    effects::derived("capture.unfiled", self.id, capture.as_uuid()).as_uuid(),
                ),
                question: format!(
                    "{} read a thought you handed it and has not filed it: \"{}\"",
                    bot.name(),
                    bots::clip(c.text().lines().next().unwrap_or(""), THOUGHT_SHOWN)
                ),
                raise: Raise::Attention {
                    cause: Attention::CaptureUnfiled { capture },
                },
            }))
    }

    /// Why a fact from outside the thread's own stream is refused before it
    /// is committed: a question about a task that is not open, as the bot's
    /// stream says it is now. A task that ends after this look owes the
    /// thread a withdrawal, which takes the question back.
    pub(super) async fn refused_beforehand(
        &self,
        command: &EngineCommand,
    ) -> Result<Option<Rejection>, Fatal> {
        let EngineCommand::RaiseDecision {
            raise: Raise::Question {
                task: Some(task), ..
            },
            ..
        } = command
        else {
            return Ok(None);
        };
        let Some(bot) = self.role().bot() else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        Ok(state
            .bot()
            .map_or(Some(Rejection::NoSuchTask { task: *task }), |b| {
                b.open_task(*task).err()
            }))
    }

    /// What replacing this thread as the bot's standing thread takes: the
    /// questions it asked about open tasks are asked again on the thread
    /// that replaced it, which reads the answers, and then it is archived.
    /// A new thread that cannot be asked now leaves the effect to another
    /// try.
    pub(super) async fn archiving(&self, bot: BotId) -> Result<Handout, Fatal> {
        let archive = Handout::Facts(vec![EngineCommand::ArchiveReplaced]);
        let state = self.bot_stream(bot).await?;
        let Some(to) = state
            .bot()
            .and_then(|b| b.standing())
            .map(|s| s.thread)
            .filter(|to| *to != self.id)
        else {
            return Ok(archive);
        };
        let Some(thread) = self.state.thread() else {
            return Ok(archive);
        };
        let questions = thread
            .open_decisions()
            .filter(|d| d.kind() == DecisionKind::Question);
        for decision in questions {
            // The new thread's question has an id of its own, from the old
            // one's, so asking twice asks once.
            let id = effects::derived("handoff", to, decision.id().as_uuid());
            let command = EngineCommand::RaiseDecision {
                decision: DecisionId::from_uuid(id.as_uuid()),
                question: decision.question().to_owned(),
                raise: decision.as_raised(),
            };
            if let Some(defer) = self.relay(to, id, command).await {
                return Ok(defer);
            }
        }
        Ok(archive)
    }
}
