//! How the actor commits: decide against its state, then write the events
//! with the effects and the steps they stand for as one batch.
//!
//! Every fact that comes from a harness or from the engine passes through
//! [`Actor::commit`] before it is an event, so that is the one place its
//! secrets are replaced. A client's command is the user's own words and is
//! kept as they sent it.

use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    Address, CommandId, EngineCommand, Event, Origin, RecordedEvent, Rejection, Sequence, StreamId,
    StreamVersion, ThreadCommand, ThreadEvent, ThreadStream, Timestamp,
};
use botd_store::{Batch, CommitError, Decision, Outcome, PendingEffect};
use uuid::Uuid;

use super::Actor;
use crate::effects::{self, Acting, Effect};
use crate::now;
use crate::steps::{self, Refusal};
use crate::store::CommitFailure;

/// What a decision leaves to commit: the decision, the events and effects it
/// owes, and the steps that commit with it.
type Decided = (
    Decision<ThreadEvent>,
    Option<(Vec<ThreadEvent>, Vec<Effect>)>,
    Vec<botd_store::PreparedStep>,
);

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
    /// Fresh, for a harness or engine fact no one retries.
    Fresh(CommandId),
}

/// Who a batch is by. Only the actor says; no command holds it.
#[derive(Clone)]
pub(super) enum Who<'a> {
    /// The origin of the message the actor was handed, which the server or
    /// the tool endpoint made from what it authenticated, or the one an
    /// effect was owed with.
    Given(&'a Origin),
    /// The daemon, for whom the turn in flight works for.
    Daemon,
    /// The daemon, for `chain`: the people and bots an inbox item or a queued
    /// turn came from, which no turn is running for yet.
    DaemonFor(Vec<Address>),
    /// The thread's agent, for whom the turn in flight works for.
    Harness,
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
}

impl Actor {
    /// What `decide` makes of the state: the decision, what it owes and the
    /// steps that commit with it. A refusal the receipt does not keep is the
    /// outcome to return at once.
    fn decided(
        &self,
        id: Id<'_>,
        origin: &Origin,
        decide: &impl Fn(&ThreadStream) -> Result<Vec<ThreadEvent>, Rejection>,
    ) -> Result<Result<Decided, Outcome>, CommitFailure> {
        let command = id.command();
        Ok(Ok(match decide(&self.state) {
            Ok(mut events) => {
                // What a client sent is theirs to say. Anything else came
                // from a harness or the engine, and may hold a secret the
                // record must not keep.
                if !matches!(id, Id::Client(..)) {
                    self.keep_secrets_out(&mut events)
                        .map_err(CommitFailure::Refused)?;
                }
                let acting = Acting {
                    identity: &self.shared.identity,
                    origin,
                };
                let mut owed = effects::owed(self.id, self.role(), &self.state, &events, &acting);
                self.owe_owner_results(&events, &acting, &mut owed);
                let rows = effects::rows(&owed);
                let steps = steps::for_events(
                    &self.shared.steps,
                    &self.whose(origin),
                    &self.state,
                    &events,
                );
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
                    &self.whose(origin),
                    command,
                    id.sent(),
                    &Refusal::Rejection(&rejection),
                );
                if !id.keeps_refusals() {
                    self.shared.steps.record(step);
                    return Ok(Err(Outcome::Rejected(rejection)));
                }
                let step = self.shared.steps.prepare(step);
                (Decision::Reject(rejection), None, vec![step])
            }
        }))
    }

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
        who: Who<'_>,
        decide: impl Fn(&ThreadStream) -> Result<Vec<ThreadEvent>, Rejection>,
    ) -> Result<Outcome, CommitFailure> {
        let command = id.command();
        let origin = self.origin_of(&who);
        let mut unknown = false;
        for attempt in 0..=STORAGE_RETRIES {
            let (decision, owed, steps) = match self.decided(id, &origin, &decide)? {
                Ok(decided) => decided,
                Err(outcome) => return Ok(outcome),
            };
            let before = self.state.version();
            let state = std::mem::replace(&mut self.state, ThreadStream::new(self.id));
            let recorded_at = now();
            let batch = Batch {
                command,
                recorded_at,
                origin: origin.clone(),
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
                                self.shared.wake(owed, Some(self.id));
                            }
                        }
                    } else if let (Some((events, owed)), Outcome::Accepted { events: seqs }) =
                        (owed, &committed.outcome)
                    {
                        self.publish(command, recorded_at, &origin, before, seqs.start, events);
                        self.shared.wake(&owed, Some(self.id));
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
                            &self.whose(&origin),
                            command,
                            id.sent(),
                            &Refusal::CommandIdTaken { stream },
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
    /// what a harness printed or a tool read never reaches the log.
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

    /// The origin of a batch by `who`.
    fn origin_of(&self, who: &Who<'_>) -> Origin {
        let identity = &self.shared.identity;
        match who {
            Who::Given(origin) => (*origin).clone(),
            Who::Daemon => identity.daemon_origin(&self.chain),
            Who::DaemonFor(chain) => identity.daemon_origin(chain),
            Who::Harness => match &self.author {
                Some(bot) => identity.reply_origin(bot.clone(), &self.chain),
                None => identity.session_origin(&self.chain),
            },
        }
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

    /// Queues every pending effect of this thread, and says how many. The
    /// store keeps one queue for every stream, so it is read page by page
    /// to the end.
    pub(super) async fn resume_pending(&mut self) -> Result<usize, CommitFailure> {
        let mine = StreamId::Thread(self.id);
        // A row written before effects kept an origin acts for the owner.
        let legacy = self
            .shared
            .identity
            .daemon_origin(std::slice::from_ref(self.shared.identity.owner()));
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
                if let Some(effect) = Effect::from_pending(pending, &legacy) {
                    // A readable effect can still refer to an event from
                    // a newer writer. Keep it pending without stopping
                    // unrelated work on this thread.
                    if let (effects::Kind::Remember, effects::Subject::Turn(turn)) =
                        (effect.kind, effect.subject)
                    {
                        match self
                            .shared
                            .origin_of(self.id, botd_store::EventRef::TurnQueued(turn))
                            .await
                        {
                            Ok(_) => {}
                            Err(crate::EngineError::Store(error))
                                if error.kind() == botd_store::ErrorKind::Corrupt =>
                            {
                                tracing::warn!(thread = %self.id, command = %pending.command, "left memory pending without a readable source");
                                continue;
                            }
                            Err(_) => return Err(CommitFailure::Storage),
                        }
                    }
                    found += 1;
                    self.todo.push_back(effect);
                } else {
                    tracing::warn!(
                        thread = %self.id,
                        command = %pending.command,
                        origin_unreadable = pending.origin_unreadable,
                        "left an unsupported effect or origin pending"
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
        origin: &Origin,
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
                    origin: Some(origin.clone()),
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
