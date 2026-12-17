//! Project commands.
//!
//! A project stream has no provider, no session and no effects, so it needs
//! no actor. Each command is loaded, decided and committed in one job on the
//! store thread, which runs jobs one at a time and so is the stream's one
//! writer.

use std::sync::Arc;

use botd_domain::{
    CommandId, Event, ProjectCommand, ProjectEvent, ProjectId, ProjectStream, RecordedEvent,
    Sequence, StreamVersion, Timestamp,
};
use botd_store::{Batch, CommitError, Decision, Outcome};

use crate::{EngineError, Shared, now};

pub(crate) async fn dispatch(
    shared: &Shared,
    project: ProjectId,
    id: CommandId,
    command: ProjectCommand,
) -> Result<Outcome, EngineError> {
    let recorded_at = now();
    let (before, events, committed) = shared
        .store
        .run(move |store| {
            let state: ProjectStream = store
                .read(|r| r.load(project))
                .map_err(EngineError::Store)?;
            let before = state.version();
            let (decision, events) = match state.decide(&command) {
                Ok(events) => (
                    Decision::Accept {
                        events: events.clone(),
                        effects: Vec::new(),
                    },
                    events,
                ),
                Err(rejection) => (Decision::Reject(rejection), Vec::new()),
            };
            let batch = Batch {
                command: id,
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
            Ok((before, events, committed))
        })
        .await
        .map_err(|_| EngineError::Unavailable)??;
    if let (false, Outcome::Accepted { events: seqs }) = (committed.duplicate, &committed.outcome)
        && !events.is_empty()
    {
        publish(shared, project, id, recorded_at, before, seqs.start, events);
    }
    Ok(committed.outcome)
}

fn publish(
    shared: &Shared,
    project: ProjectId,
    command: CommandId,
    recorded_at: Timestamp,
    before: StreamVersion,
    first: Sequence,
    events: Vec<ProjectEvent>,
) {
    let recorded: Arc<[RecordedEvent]> = (0u64..)
        .zip(events)
        .map(|(n, event)| RecordedEvent {
            sequence: Sequence(first.0 + n),
            version: StreamVersion(before.0 + n + 1),
            command,
            recorded_at,
            event: Event::Project { project, event },
        })
        .collect();
    let _ = shared.committed.send(recorded);
}
