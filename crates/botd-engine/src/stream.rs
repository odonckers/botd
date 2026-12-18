//! Commands on a stream that has no actor: a project's and a bot's.
//!
//! Such a stream has no provider and no session, so it needs no writer of its
//! own. Each command is loaded, decided and committed in one job on the
//! store thread, which runs jobs one at a time and so is the stream's one
//! writer.

use std::sync::Arc;

use botd_domain::{CommandId, Event, RecordedEvent, Rejection, Sequence, StreamVersion, Timestamp};
use botd_store::{Batch, CommitError, Decision, NewEffect, Outcome, Stream};

use crate::{EngineError, Shared, now};

/// What a command decided: the events, and the effects they owe outside
/// their stream.
pub(crate) type Decided<E> = Result<(Vec<E>, Vec<NewEffect>), Rejection>;

/// Loads stream `id`, decides `command` against it with `decide`, commits
/// the events and the effects they owe under `command`, and publishes the
/// events once they are durable. A command id seen before returns its first
/// outcome and publishes nothing.
pub(crate) async fn dispatch<S>(
    shared: &Shared,
    id: S::Id,
    command: CommandId,
    decide: impl FnOnce(&S) -> Decided<S::Event> + Send + 'static,
) -> Result<Outcome, EngineError>
where
    S: Stream + Send + 'static,
    S::Id: Send + 'static,
    S::Event: Send + 'static,
{
    let recorded_at = now();
    let (before, published, committed) = shared
        .store
        .run(move |store| {
            let state: S = store.read(|r| r.load(id)).map_err(EngineError::Store)?;
            let before = state.version();
            let (decision, events) = match decide(&state) {
                Ok((events, effects)) => (
                    Decision::Accept {
                        events: events.clone(),
                        effects,
                    },
                    events,
                ),
                Err(rejection) => (Decision::Reject(rejection), Vec::new()),
            };
            let batch = Batch {
                command,
                recorded_at,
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
            Ok::<_, EngineError>((before, published, (committed.outcome, committed.duplicate)))
        })
        .await
        .map_err(|_| EngineError::Unavailable)??;
    let (outcome, duplicate) = committed;
    if let (false, Outcome::Accepted { events: seqs }) = (duplicate, &outcome)
        && !published.is_empty()
    {
        publish(shared, command, recorded_at, before, seqs.start, published);
    }
    Ok(outcome)
}

fn publish(
    shared: &Shared,
    command: CommandId,
    recorded_at: Timestamp,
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
            event,
        })
        .collect();
    let _ = shared.committed.send(recorded);
}
