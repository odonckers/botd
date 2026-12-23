//! A standing thread's side of its bot's memory: telling the memory server
//! what a turn said, and the item in the person's queue that says the
//! server failed the bot.
//!
//! The item is one per thread while the fault stands. It is raised when a
//! call fails in a way a person can mend, and goes when the server next
//! answers this thread.

use botd_domain::{Attention, EngineCommand, Raise, TurnId, Withdraw};
use uuid::Uuid;

use super::commit::{Id, Who};
use super::{Actor, Fatal, Msg};
use crate::bots::{self, MemoryFault, REMEMBER_RETRY, RememberJob};
use crate::effects::{self, Effect};

/// A crash can hide a refusal. Never resend under a later grant.
const UNCERTAIN: &str = "scoped memory write outcome unknown";

/// How a call to the memory server for a turn ended.
pub(crate) enum Remembered {
    Stored,
    /// A scoped credential refusal needs a durable, redacted audit.
    Denied,
    /// The server refused the turn in a way sending it again cannot mend.
    /// The turn is given up on, with the reason.
    Dropped(String),
    /// The server could not be reached, failed, or refused the bot's
    /// credentials. The effect stays pending and is tried again.
    Retry(MemoryFault),
}

impl Remembered {
    /// Restoring a scoped grant must not authorize a backlog of denied turns.
    pub(super) fn for_write<T>(answer: &Result<T, botd_memory::Error>, scoped: bool) -> Self {
        match Self::of(answer) {
            Self::Retry(MemoryFault::Credentials(_)) if scoped => Self::Denied,
            outcome => outcome,
        }
    }

    /// What the memory server's answer to a `remember` means for the turn.
    ///
    /// A refusal of the request, or a server that does not offer the call,
    /// answers the same way every time, so the turn is given up on. A server
    /// that cannot be reached, fails, or refuses for want of a credential a
    /// person can still add, gets another try.
    pub(crate) fn of<T>(answer: &Result<T, botd_memory::Error>) -> Self {
        match answer {
            Ok(_) => Self::Stored,
            Err(error) => match MemoryFault::of(error) {
                Some(fault) => Self::Retry(fault),
                None => Self::Dropped(error.to_string()),
            },
        }
    }
}

impl Actor {
    /// What the bot's memory is to be told of `turn`, or `None` when there
    /// is nothing to tell: no memory server, or the turn has no reply.
    pub(super) async fn remembering(
        &self,
        turn: TurnId,
        effect: &Effect,
    ) -> Result<Option<RememberJob>, Fatal> {
        let queued = self
            .shared
            .origin_of(self.id, botd_store::EventRef::TurnQueued(turn))
            .await?;
        if self.foreign_origin(&effect.origin)
            || self.restricted_work(turn, queued.as_ref()).await?
        {
            self.record_dropped(effect, "peer work requires separate memory authorization");
            return Ok(None);
        }
        let (Ok(memory), Some(thread)) = (&self.shared.memory, self.state.thread()) else {
            return Ok(None);
        };
        let Some(bot) = thread.role().standing_bot() else {
            return Ok(None);
        };
        let name = if memory.scoped_socket() {
            // Never redirect a pending turn to the new occupant of a name.
            let directory = self.shared.bots.directory();
            let agent = directory
                .decl(bot)
                .and_then(|decl| directory.memory_agent(bot, &decl.name));
            if agent.is_none() {
                self.record_dropped(effect, "no stable memory identity for this thread");
            }
            agent
        } else {
            self.bot_stream(bot).await?.bot().map(|b| b.name().clone())
        };
        Ok(name.and_then(|name| bots::remember_job(thread, turn, name)))
    }

    /// Records the turn in the bot's memory on a task of its own, so a slow
    /// memory server holds up neither the actor nor the runner. Only retryable
    /// failures leave the effect pending.
    pub(super) async fn remember(&mut self, effect: Effect, job: RememberJob) -> Result<(), Fatal> {
        self.settling.retain(|task| !task.is_finished());
        let Ok(memory) = self.shared.memory.clone() else {
            return Err(Fatal::Storage);
        };
        let id = effect.id;
        let shared = self.shared.clone();
        let scoped = memory.scoped_socket();
        match shared
            .store
            .run(move |s| s.claim_effect_attempt(id, crate::now(), UNCERTAIN, scoped))
            .await
        {
            Ok(Ok(true)) => {}
            Ok(Ok(false)) => {
                self.running.remove(&id);
                self.record_dropped(&effect, UNCERTAIN);
                return self.record_done(&effect, &[]).await;
            }
            _ => return Err(Fatal::Storage),
        }
        let me = self.me.clone();
        let memory = memory.acting(effect.origin.clone());
        let task = tokio::spawn(async move {
            let answer = memory.remember(&job.bot, &job.memory).await;
            let outcome = Remembered::for_write(&answer, memory.scoped_socket());
            if let (Remembered::Retry(_), Err(e)) = (&outcome, &answer) {
                if memory.scoped_socket() {
                    let cleared = shared
                        .store
                        .run(move |s| s.clear_effect_error(id, UNCERTAIN))
                        .await;
                    if !matches!(cleared, Ok(Ok(true))) {
                        let outcome = Remembered::Dropped(UNCERTAIN.to_owned());
                        let _ = me.send(Msg::Remembered { effect, outcome });
                        return;
                    }
                }
                tracing::warn!(bot = %job.bot, error = %e, "a turn was not remembered; trying again later");
                tokio::time::sleep(REMEMBER_RETRY).await;
            }
            let _ = me.send(Msg::Remembered { effect, outcome });
        });
        self.settling.push(task.abort_handle());
        Ok(())
    }

    /// Takes in what the memory server did with a turn. Any answer, a
    /// refusal that ends the turn's effect included, shows the server is
    /// there, so what said it was not is no longer true.
    pub(super) async fn remembered(
        &mut self,
        effect: Effect,
        outcome: Remembered,
    ) -> Result<(), Fatal> {
        self.running.remove(&effect.id);
        match outcome {
            Remembered::Stored => {
                self.memory_reached().await?;
                self.record_done(&effect, &[]).await?;
            }
            Remembered::Denied => {
                let step = self.dropped_step(&effect, "scoped memory write denied");
                let audit = self.shared.steps.prepare(step);
                let written = self.shared.store.run(move |s| s.commit_audit(audit)).await;
                if !matches!(written, Ok(Ok(()))) {
                    return Err(Fatal::Storage);
                }
                self.memory_reached().await?;
                self.record_done(&effect, &[]).await?;
            }
            Remembered::Dropped(why) => {
                self.memory_reached().await?;
                self.record_dropped(&effect, &why);
                self.record_done(&effect, &[]).await?;
            }
            Remembered::Retry(fault) => {
                self.memory_missing(&fault).await?;
                self.todo.push_back(effect);
            }
        }
        Ok(())
    }

    /// Raises the item that says the memory server failed the bot, unless
    /// one is open: a bot that runs a turn a minute while the server is down
    /// raises one item, and writes nothing more.
    ///
    /// The item's ids come from the stream's version, so a second outage
    /// gets an item of its own and a repeat of this call changes nothing.
    pub(super) async fn memory_missing(&mut self, fault: &MemoryFault) -> Result<(), Fatal> {
        if self.state.thread().is_none() || self.memory_item_open() {
            return Ok(());
        }
        let version = Uuid::from_u128(u128::from(self.state.version().0));
        let id = effects::derived("memory.unreachable", self.id, version);
        let command = EngineCommand::RaiseDecision {
            decision: botd_domain::DecisionId::from_uuid(id.as_uuid()),
            question: fault.sentence(),
            raise: Raise::Attention {
                cause: Attention::MemoryUnreachable,
            },
        };
        if let botd_store::Outcome::Rejected(rejection) = self
            .commit(Id::Derived(id), Who::Daemon, |s| s.decide_engine(&command))
            .await?
        {
            tracing::warn!(thread = %self.id, %rejection, "the memory item was refused");
        }
        Ok(())
    }

    /// Takes the memory item back: the server answered. Does nothing when
    /// none is open.
    pub(super) async fn memory_reached(&mut self) -> Result<(), Fatal> {
        if !self.memory_item_open() {
            return Ok(());
        }
        let command = EngineCommand::WithdrawDecisions {
            scope: Withdraw::Attention {
                cause: Attention::MemoryUnreachable,
            },
        };
        self.record(&command).await
    }

    fn memory_item_open(&self) -> bool {
        self.state.thread().is_some_and(|t| {
            t.open_decisions()
                .any(|d| d.kind().attention() == Some(Attention::MemoryUnreachable))
        })
    }
}
