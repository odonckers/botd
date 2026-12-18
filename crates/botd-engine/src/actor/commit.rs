//! How the actor commits: decide against its state, then write the events
//! with the effects and the steps they stand for as one batch.
//!
//! Every fact that comes from a provider or from the engine passes through
//! [`Actor::commit`] before it is an event, so that is the one place its
//! secrets are replaced. A client's command is the user's own words and is
//! kept as they sent it.

use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    CommandId, EngineCommand, Event, RecordedEvent, Rejection, Sequence, StreamId, StreamVersion,
    ThreadCommand, ThreadEvent, ThreadStream, Timestamp,
};
use botd_store::{Batch, CommitError, Decision, Outcome, PendingEffect, Via};
use uuid::Uuid;

use super::Actor;
use crate::effects::{self, Effect};
use crate::now;
use crate::steps::{self, Refusal};
use crate::store::CommitFailure;

/// How often a commit whose outcome is unknown is retried under its own id
/// before the actor stops.
const STORAGE_RETRIES: u32 = 3;

/// A batch's command id, which says whether a refusal is kept in its
/// receipt and whose words the batch holds.
#[derive(Clone, Copy)]
pub(super) enum Id<'a> {
    /// A client's, with the command it sent. A retry under it gets the same
    /// answer.
    Client(CommandId, &'a ThreadCommand),
    /// An effect's. Its receipt, refusal or not, completes the effect.
    Effect(CommandId),
    /// Derived by the engine for a step it takes again under the same id,
    /// as starting a turn or recovering one. A kept refusal would answer
    /// every later attempt at the step.
    Derived(CommandId),
    /// Fresh, for a provider or engine fact no one retries.
    Fresh(CommandId),
}

impl<'a> Id<'a> {
    pub(super) fn fresh() -> Self {
        Self::Fresh(CommandId::from_uuid(Uuid::now_v7()))
    }

    pub(super) const fn command(self) -> CommandId {
        match self {
            Self::Client(id, _) | Self::Effect(id) | Self::Derived(id) | Self::Fresh(id) => id,
        }
    }

    const fn keeps_refusals(self) -> bool {
        matches!(self, Self::Client(..) | Self::Effect(_))
    }

    /// The command a client sent, if a client sent this one.
    const fn sent(self) -> Option<&'a ThreadCommand> {
        match self {
            Self::Client(_, command) => Some(command),
            _ => None,
        }
    }

    const fn via(self) -> Via {
        match self {
            Self::Client(..) => Via::User,
            _ => Via::Daemon,
        }
    }
}

impl Actor {
    /// Decides with `decide` against the current state and commits the
    /// result under `id`: the events and the effects they owe, or the
    /// rejection if `id` keeps refusals. Publishes the events once
    /// committed and queues the effects.
    ///
    /// The steps the events stand for, and the step of a refusal, commit
    /// with the batch. A refusal the batch does not keep
    /// ([`Id::keeps_refusals`]) is recorded as a step on its own, since no
    /// batch carries it.
    ///
    /// When the store's outcome is unknown, the state is reloaded from the
    /// log and the same id is committed again: if the first attempt landed,
    /// the receipt answers and nothing is decided twice. When the store
    /// refuses the batch, nothing was written; the state is reloaded and
    /// the refusal returned for the caller to judge.
    pub(super) async fn commit(
        &mut self,
        id: Id<'_>,
        decide: impl Fn(&ThreadStream) -> Result<Vec<ThreadEvent>, Rejection>,
    ) -> Result<Outcome, CommitFailure> {
        let command = id.command();
        let mut unknown = false;
        for attempt in 0..=STORAGE_RETRIES {
            let (decision, owed, steps) = match decide(&self.state) {
                Ok(mut events) => {
                    // What a client sent is theirs to say. Anything else
                    // came from a provider or the engine, and may hold a
                    // secret the record must not keep.
                    if !matches!(id, Id::Client(..)) {
                        self.keep_secrets_out(&mut events)
                            .map_err(CommitFailure::Refused)?;
                    }
                    let owed = effects::owed(self.id, self.role(), &self.state, &events);
                    let rows = effects::rows(&owed);
                    let steps =
                        steps::for_events(&self.shared.steps, self.whose(), &self.state, &events);
                    (
                        Decision::Accept {
                            events: events.clone(),
                            effects: rows,
                        },
                        Some((events, owed)),
                        steps,
                    )
                }
                Err(rejection) => {
                    let step = steps::refused(
                        self.whose(),
                        command,
                        id.sent(),
                        &Refusal::Rejection(&rejection),
                        id.via(),
                    );
                    if !id.keeps_refusals() {
                        self.shared.steps.record(step);
                        return Ok(Outcome::Rejected(rejection));
                    }
                    let step = self.shared.steps.prepare(step);
                    (Decision::Reject(rejection), None, vec![step])
                }
            };
            let before = self.state.version();
            let state = std::mem::replace(&mut self.state, ThreadStream::new(self.id));
            let recorded_at = now();
            let batch = Batch {
                command,
                recorded_at,
                steps,
                decision,
            };
            let result = self
                .shared
                .store
                .commit(state, batch)
                .await
                .map_err(|_| CommitFailure::Storage)?;
            match result {
                Ok(committed) => {
                    self.state = committed.state;
                    if committed.duplicate {
                        if unknown {
                            // The first attempt landed; pick up what it owes.
                            self.resume_pending().await?;
                            if let Some((_, owed)) = &owed {
                                self.wake(owed);
                            }
                        }
                    } else if let (Some((events, owed)), Outcome::Accepted { events: seqs }) =
                        (owed, &committed.outcome)
                    {
                        self.publish(command, recorded_at, before, seqs.start, events);
                        self.wake(&owed);
                        self.todo
                            .extend(owed.into_iter().filter(|e| e.target == self.id));
                    }
                    return Ok(committed.outcome);
                }
                Err(CommitFailure::Storage) => {
                    tracing::warn!(thread = %self.id, %command, attempt, "a commit failed; retrying under the same id");
                    unknown = true;
                    self.reload().await?;
                    tokio::time::sleep(Duration::from_millis(50 << attempt)).await;
                }
                Err(CommitFailure::Refused(e)) => {
                    tracing::warn!(thread = %self.id, %command, error = %e, "the store refused a batch");
                    if let (CommitError::CommandIdTaken { stream, .. }, Id::Client(..)) = (&e, id) {
                        self.shared.steps.record(steps::refused(
                            self.whose(),
                            command,
                            id.sent(),
                            &Refusal::CommandIdTaken { stream },
                            id.via(),
                        ));
                    }
                    self.reload().await?;
                    return Err(CommitFailure::Refused(e));
                }
            }
        }
        Err(CommitFailure::Storage)
    }

    /// Replaces every secret in `events` with [`botd_store::REDACTED`], so
    /// what a provider printed or a tool read never reaches the log.
    ///
    /// An event that cannot be turned into JSON and back could not be stored
    /// either, which is what the error says.
    fn keep_secrets_out(&self, events: &mut [ThreadEvent]) -> Result<(), CommitError> {
        for (index, event) in events.iter_mut().enumerate() {
            self.shared
                .steps
                .redactor()
                .redact_json(event)
                .map_err(|e| CommitError::Unencodable {
                    index,
                    reason: e.to_string(),
                })?;
        }
        Ok(())
    }

    async fn reload(&mut self) -> Result<(), CommitFailure> {
        let id = self.id;
        match self.shared.store.run(move |s| s.read(|r| r.load(id))).await {
            Ok(Ok(state)) => {
                self.state = state;
                Ok(())
            }
            _ => Err(CommitFailure::Storage),
        }
    }

    /// Has the actor of each other thread an effect is owed to carry it out.
    /// The effect is already pending in the store, so an actor that is not
    /// reached picks it up when it starts.
    fn wake(&self, owed: &[Effect]) {
        let others: std::collections::BTreeSet<_> = owed
            .iter()
            .map(|e| e.target)
            .filter(|target| *target != self.id)
            .collect();
        for target in others {
            let (done, _) = tokio::sync::oneshot::channel();
            self.shared.send(target, super::Msg::Resume { done });
        }
    }

    /// Queues every pending effect of this thread, and says how many. The
    /// store keeps one queue for every stream, so it is read page by page
    /// to the end.
    pub(super) async fn resume_pending(&mut self) -> Result<usize, CommitFailure> {
        let mine = StreamId::Thread(self.id);
        let mut after = None;
        let mut found = 0;
        loop {
            let page: Vec<PendingEffect> = self
                .shared
                .store
                .run(move |s| s.read(|r| r.pending_effects(after, botd_store::MAX_PAGE)))
                .await
                .map_err(|_| CommitFailure::Storage)?
                .map_err(|_| CommitFailure::Storage)?;
            let Some(last) = page.last() else {
                return Ok(found);
            };
            after = Some(last.position);
            for pending in page.iter().filter(|p| p.target == mine) {
                found += 1;
                if let Some(effect) = Effect::from_pending(pending) {
                    self.todo.push_back(effect);
                } else {
                    tracing::warn!(
                        thread = %self.id,
                        kind = %pending.kind.0,
                        "left a pending effect this build does not know"
                    );
                }
            }
        }
    }

    /// Publishes committed events stamped as the log keeps them, so a
    /// subscriber folds the same timestamps a later read returns.
    fn publish(
        &self,
        id: CommandId,
        recorded_at: Timestamp,
        before: StreamVersion,
        first: Sequence,
        events: Vec<ThreadEvent>,
    ) {
        let recorded: Arc<[RecordedEvent]> = events
            .into_iter()
            .enumerate()
            .map(|(n, event)| {
                let n = n as u64;
                RecordedEvent {
                    sequence: Sequence(first.0 + n),
                    version: StreamVersion(before.0 + n + 1),
                    command: id,
                    recorded_at,
                    event: Event::Thread {
                        thread: self.id,
                        event,
                    },
                }
            })
            .collect();
        let _ = self.shared.committed.send(recorded);
    }
}

/// Decides several facts as one batch, each against the state the earlier
/// ones lead to.
///
/// An event the domain decided but does not apply is a domain bug. The
/// batch is returned as far as it got, that event included; the store
/// refuses it, which stops the actor, and the next actor recovers the
/// thread.
pub(super) fn decide_all(
    state: &ThreadStream,
    commands: &[EngineCommand],
) -> Result<Vec<ThreadEvent>, Rejection> {
    if let [command] = commands {
        return state.decide_engine(command);
    }
    let mut scratch = state.clone();
    let mut events = Vec::new();
    for command in commands {
        for event in scratch.decide_engine(command)? {
            let applied = scratch.apply(&event, now());
            events.push(event);
            if applied.is_err() {
                return Ok(events);
            }
        }
    }
    Ok(events)
}
