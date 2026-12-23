//! Commands on a stream that has no actor: a project's and a bot's.
//!
//! Such a stream has no harness and no session, so it needs no writer of its
//! own. Each command is loaded, decided and committed in one job on the
//! store thread, which runs jobs one at a time and so is the stream's one
//! writer. The effects a bot's events owe are committed with them, and the
//! threads that owe their carrying out are woken once the commit is durable.

use std::sync::Arc;

use botd_domain::{
    BotEvent, BotId, BotStream, CommandId, Event, Origin, RecordedEvent, Rejection, Sequence,
    StreamVersion, Timestamp,
};
use botd_store::{Batch, CommitError, Decision, Outcome, Stream};

use crate::effects::{self, Effect};
use crate::{EngineError, Shared, now};

/// What a command decided: the events, and the effects they owe outside
/// their stream.
pub(crate) type Decided<E> = Result<(Vec<E>, Vec<Effect>), Rejection>;

/// Loads stream `id`, decides `command` against it with `decide`, commits
/// the events and the effects they owe under `command`, and publishes the
/// events and wakes the threads that owe the effects once they are durable.
/// A command id seen before returns its first outcome and does neither.
pub(crate) async fn dispatch<S>(
    shared: &Arc<Shared>,
    id: S::Id,
    command: CommandId,
    origin: Origin,
    decide: impl FnOnce(&S) -> Decided<S::Event> + Send + 'static,
) -> Result<Outcome, EngineError>
where
    S: Stream + Send + 'static,
    S::Id: Send + 'static,
    S::Event: Send + 'static,
{
    let recorded_at = now();
    let stored = origin.clone();
    let (before, published, owed, committed) = shared
        .store
        .run(move |store| {
            let state: S = store.read(|r| r.load(id)).map_err(EngineError::Store)?;
            let before = state.version();
            let (decision, events, owed) = match decide(&state) {
                Ok((events, owed)) => (
                    Decision::Accept {
                        events: events.clone(),
                        effects: effects::rows(&owed),
                    },
                    events,
                    owed,
                ),
                Err(rejection) => (Decision::Reject(rejection), Vec::new(), Vec::new()),
            };
            let batch = Batch {
                command,
                recorded_at,
                origin: stored,
                steps: vec![],
                decision,
            };
            let committed = store.commit(state, batch).map_err(|e| match e {
                CommitError::CommandIdTaken { stream, .. } => {
                    EngineError::CommandIdTaken { stream }
                }
                CommitError::Storage(_) => EngineError::Unavailable,
                refused => EngineError::Refused(refused.to_string()),
            })?;
            let published: Vec<Event> = events
                .into_iter()
                .map(|event| committed.state.wrap(event))
                .collect();
            Ok::<_, EngineError>((
                before,
                published,
                owed,
                (committed.outcome, committed.duplicate),
            ))
        })
        .await
        .map_err(|_| EngineError::Unavailable)??;
    let (outcome, duplicate) = committed;
    if let (false, Outcome::Accepted { events: seqs }) = (duplicate, &outcome)
        && !published.is_empty()
    {
        publish(
            shared,
            command,
            recorded_at,
            &origin,
            before,
            seqs.start,
            published,
        );
        shared.wake(&owed, None);
    }
    Ok(outcome)
}

/// Decides a fact on a bot's stream with `decide` and commits it under `id`
/// with the effects it owes, then wakes the threads that carry them out. A
/// refusal is an answer, not an error.
pub(crate) async fn bot_fact(
    shared: &Arc<Shared>,
    bot: BotId,
    id: CommandId,
    origin: Origin,
    decide: impl FnOnce(&BotStream) -> Result<Vec<BotEvent>, Rejection> + Send + 'static,
) -> Result<Outcome, EngineError> {
    let identity = shared.identity.clone();
    let acting_origin = origin.clone();
    dispatch::<BotStream>(shared, bot, id, origin, move |state| {
        let events = decide(state)?;
        let acting = effects::Acting {
            identity: &identity,
            origin: &acting_origin,
        };
        let owed = effects::bot_owed(state, &events, &acting);
        Ok((events, owed))
    })
    .await
}

pub(crate) fn publish(
    shared: &Shared,
    command: CommandId,
    recorded_at: Timestamp,
    origin: &Origin,
    before: StreamVersion,
    first: Sequence,
    events: Vec<Event>,
) {
    let recorded: Arc<[RecordedEvent]> = (0u64..)
        .zip(events)
        .map(|(n, event)| RecordedEvent {
            sequence: Sequence(first.0 + n),
            version: StreamVersion(before.0 + n + 1),
            command,
            recorded_at,
            origin: Some(origin.clone()),
            event,
        })
        .collect();
    let _ = shared.committed.send(recorded);
}
