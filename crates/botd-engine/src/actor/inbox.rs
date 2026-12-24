//! A thread's inbox and the tasks around it: delivering what waits, giving
//! up on what no longer matters, and the facts the effects about a task or a
//! worker owe.

use std::time::Duration;

use botd_domain::{
    BotEngineCommand, BotId, BotStream, CommandId, EngineCommand, InboxId, InboxSource, InboxState,
    Origin, TaskId, ThreadId, ThreadRole, ThreadStream, TurnId,
};
use botd_store::Outcome;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::commit::{Id, Who};
use super::{Actor, Fatal, Handout, Msg};
use crate::effects::{self, Effect};
use crate::{EngineError, bots, stream};

/// Holds back the next try of an inbox item whose turn ended before the
/// harness took its prompt, so a harness that keeps failing is not asked
/// again at once, without end. It lives only as long as the actor: a new
/// actor tries the item again straight away.
#[derive(Default)]
pub(super) struct Redelivery {
    /// No try of an item that was tried before may start earlier.
    not_before: Option<Instant>,
    /// The instant a wake is set for.
    waking: Option<Instant>,
}

/// What an inbox item is about, as far as whether it still matters.
enum About {
    /// The task the item names or a worker thread serves.
    Task(TaskId),
    /// The thought the item carries.
    Capture(InboxId),
}

impl About {
    /// What an item from `source` is about, for a thread of `role`.
    fn of(role: ThreadRole, source: InboxSource) -> Option<Self> {
        match source {
            InboxSource::Capture { capture } => Some(Self::Capture(capture)),
            _ => role.task().or_else(|| source.task()).map(Self::Task),
        }
    }
}

/// The wait before an inbox item is tried a second time. It doubles for each
/// try after, up to [`REDELIVERY_LIMIT`].
const REDELIVERY: Duration = Duration::from_secs(2);
const REDELIVERY_LIMIT: Duration = Duration::from_secs(60);

impl Actor {
    /// Queues the turn that delivers the oldest inbox item nothing has
    /// delivered, when the thread has nothing else to do. An item that no
    /// longer matters, because the task it is about has ended, is dropped
    /// instead: a worker whose task ended reads nothing more. Says whether
    /// it did something that makes another look worth taking.
    pub(super) async fn deliver_inbox(&mut self) -> Result<bool, Fatal> {
        let Some(thread) = self.state.thread() else {
            return Ok(false);
        };
        // A thread that was replaced takes no more work.
        if thread.is_archived() {
            return Ok(false);
        }
        let Some(entry) = thread
            .next_inbox()
            .filter(|e| thread.inbox_state(e) == InboxState::Pending)
        else {
            return Ok(false);
        };
        let (item, tried) = (entry.id(), entry.attempts());
        // What the daemon does with the item acts for whoever queued it.
        let chain = self
            .shared
            .chain_of(self.id, botd_store::EventRef::InboxQueued(item))
            .await?;
        // The owner coordinator owes a durable receipt for this answer.
        // It has no prompt for the signed-in model.
        if self.local_receipt(entry.source()) || self.moot(entry.source()).await? {
            let id = Id::Derived(effects::derived("inbox.drop", self.id, item.as_uuid()));
            let command = EngineCommand::DropInbox { item };
            return match self
                .commit(id, Who::DaemonFor(chain), |s| s.decide_engine(&command))
                .await?
            {
                Outcome::Accepted { events } => Ok(events.start != events.end),
                Outcome::Rejected(rejection) => {
                    tracing::error!(thread = %self.id, item = %item, %rejection, "an inbox item was not dropped");
                    Ok(false)
                }
            };
        }
        if tried > 0 {
            // A direct-owner profile will refuse every inbox turn. Preserve
            // the pending item for cancellation or a change of profile, but
            // avoid recording the same failed delivery on every wake.
            if self
                .shared
                .drivers
                .get(thread.profile())
                .is_some_and(|driver| driver.requires_direct_owner())
            {
                return Ok(false);
            }
            let now = Instant::now();
            if let Some(at) = self.redelivery.not_before.filter(|at| *at > now) {
                self.wake_at(at);
                return Ok(false);
            }
        }
        let (id, turn, prompt) = effects::delivery(self.id, item, tried);
        let command = EngineCommand::DeliverInbox { item, turn, prompt };
        match self
            .commit(Id::Derived(id), Who::DaemonFor(chain), |s| {
                s.decide_engine(&command)
            })
            .await?
        {
            Outcome::Accepted { events } => {
                let wait = REDELIVERY
                    .saturating_mul(2u32.saturating_pow(tried))
                    .min(REDELIVERY_LIMIT);
                self.redelivery.not_before = Some(Instant::now() + wait);
                Ok(events.start != events.end)
            }
            Outcome::Rejected(rejection) => {
                tracing::error!(thread = %self.id, item = %item, %rejection, "an inbox item was refused");
                Ok(false)
            }
        }
    }

    pub(super) async fn restricted_turn(&self, turn: TurnId) -> Result<bool, Fatal> {
        let Some(bot) = self.role().bot() else {
            return Ok(false);
        };
        let carried = self
            .state
            .thread()
            .and_then(|t| t.carried_source(turn))
            .and_then(|source| source.task());
        let worker = self.role().task();
        if carried.is_none() && worker.is_none() {
            return Ok(false);
        }
        let state = self.bot_stream(bot).await?;
        Ok(worker
            .into_iter()
            .chain(carried)
            .any(|task| state.bot().and_then(|b| b.local_task(task)).is_none()))
    }

    /// Whether an item from `source` no longer matters to this thread: it is
    /// about a task that has ended or a thought the bot filed, or the thread
    /// is a worker whose task has ended.
    async fn moot(&self, source: InboxSource) -> Result<bool, Fatal> {
        let Some(bot) = self.role().bot() else {
            return Ok(false);
        };
        let Some(about) = About::of(self.role(), source) else {
            return Ok(false);
        };
        let state = self.bot_stream(bot).await?;
        let record = state.bot();
        Ok(!match about {
            About::Capture(capture) => record
                .and_then(|b| b.capture(capture))
                .is_some_and(|c| c.filed().is_none()),
            About::Task(task) => record
                .and_then(|b| b.local_task(task))
                .is_some_and(|t| t.phase().is_open()),
        })
    }

    /// Has the actor look at its inbox again at `at`, once.
    fn wake_at(&mut self, at: Instant) {
        if self.redelivery.waking == Some(at) {
            return;
        }
        self.redelivery.waking = Some(at);
        self.settling.retain(|task| !task.is_finished());
        let me = self.me.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep_until(at).await;
            let (done, _) = oneshot::channel();
            let _ = me.send(Msg::Resume { done });
        });
        self.settling.push(task.abort_handle());
    }

    /// Looks at the effect again after the pause that follows a failed try.
    pub(super) fn try_again_later(&mut self) {
        self.wake_at(Instant::now() + REDELIVERY);
    }

    /// The commands that create this thread as the bot's stream says it is
    /// made, or `None` when the bot's stream no longer says it exists.
    pub(super) async fn opening(&self, bot: BotId) -> Result<Option<Vec<EngineCommand>>, Fatal> {
        let state = self.bot_stream(bot).await?;
        Ok(bots::creation(
            &state,
            self.id,
            &self.shared.bots.directory(),
        ))
    }

    /// What telling this thread what a worker's turn came to takes: the
    /// fact, when this thread reads it; nothing, when its task is no longer
    /// open and nobody is waiting for it; or, when this was the bot's
    /// standing thread and a new one took its place, the new thread is told
    /// instead. A new thread that cannot be told now leaves the effect to
    /// another try.
    pub(super) async fn resulting(
        &self,
        effect: &Effect,
        worker: ThreadId,
        turn: TurnId,
    ) -> Result<Option<Handout>, Fatal> {
        let Some(bot) = self.role().bot() else {
            return Ok(None);
        };
        let stream: ThreadStream = self
            .shared
            .store
            .run(move |s| s.read(|r| r.load(worker)))
            .await
            .map_err(|_| Fatal::Storage)?
            .map_err(|e| {
                tracing::warn!(thread = %self.id, error = %e, "could not read a worker's stream");
                Fatal::Storage
            })?;
        let Some(found) = stream.thread() else {
            return Ok(None);
        };
        let Some(task) = found.role().task() else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        let Some(record) = state.bot() else {
            return Ok(None);
        };
        if !record.local_task(task).is_some_and(|t| t.phase().is_open()) {
            return Ok(None);
        }
        let to = match self.role() {
            ThreadRole::Standing { .. } => record.standing().map(|s| s.thread),
            _ => Some(self.id),
        };
        let Some(to) = to else {
            return Ok(None);
        };
        // What the worker's turn came to follows the steps that led to that
        // turn, not to the thread that started the worker, so a chain of
        // bots that answer each other through workers still ends at the
        // limit. A turn this stream no longer holds counts as the limit.
        let hops = found.turn(turn).map_or_else(
            || self.shared.bots.directory().max_hops(),
            botd_domain::Turn::hops,
        );
        let command = EngineCommand::QueueInbox {
            item: effects::inbox_id(to, "result", effect.id.as_uuid()),
            source: InboxSource::WorkerResult {
                task,
                thread: worker,
            },
            text: bots::result_text(found, turn),
            hops,
        };
        if to == self.id {
            return Ok(Some(Handout::Facts(vec![command])));
        }
        let id = effects::derived("relay", to, effect.id.as_uuid());
        Ok(self.relay(to, id, command, effect.origin.clone()).await)
    }

    /// Hands a fact to another thread's actor, under `id`, and waits for its
    /// answer. `None` when it took it, or refused it for good; `Defer` when
    /// it could not be asked now.
    pub(super) async fn relay(
        &self,
        to: ThreadId,
        id: CommandId,
        command: EngineCommand,
        origin: Origin,
    ) -> Option<Handout> {
        let (reply, rx) = oneshot::channel();
        self.shared.send(
            to,
            Msg::Engine {
                id,
                command,
                origin,
                reply,
            },
        );
        match rx.await {
            Ok(Ok(Outcome::Accepted { .. })) => None,
            Ok(Ok(Outcome::Rejected(rejection))) => {
                tracing::warn!(thread = %self.id, %to, %rejection, "the thread that replaced this one refused a fact handed on");
                None
            }
            Ok(Err(_)) | Err(_) => Some(Handout::Defer),
        }
    }

    /// Records a fact on the bot's stream under the effect's own command id,
    /// so the record and the end of the effect are one commit.
    pub(super) async fn record_bot_fact(
        &self,
        effect: &Effect,
        bot: BotId,
        command: BotEngineCommand,
    ) -> Result<(), Fatal> {
        let origin = effect.origin.clone();
        let outcome = stream::bot_fact(&self.shared, bot, effect.id, origin, move |s| {
            s.decide(&command)
        })
        .await;
        match outcome {
            Ok(_) => Ok(()),
            Err(EngineError::Unavailable) => Err(Fatal::Storage),
            Err(error) => Err(Fatal::Refused(error.to_string())),
        }
    }

    pub(super) async fn bot_stream(&self, bot: BotId) -> Result<BotStream, Fatal> {
        self.shared
            .store
            .run(move |s| s.read(|r| r.load(bot)))
            .await
            .map_err(|_| Fatal::Storage)?
            .map_err(|e| {
                tracing::warn!(thread = %self.id, error = %e, "could not read a bot's stream");
                Fatal::Storage
            })
    }
}
