//! Durable acceptance only. No local inbox or runner is authorized by a peer receipt.
use std::sync::Arc;

use botd_domain::federation::{Denial, Subject};
use botd_domain::{BotEngineCommand, BotStream, TaskId};
pub use botd_store::PeerTask;
use botd_store::{Batch, Decision, Outcome, PeerCommitError};

use crate::{Engine, now, stream};

/// A trusted receiver with an authenticated frame and live policy.
/// Both operations must be synchronous, nonblocking and free of store I/O.
pub trait PeerAuthority: Send + 'static {
    type Guard<'a>
    where
        Self: 'a;
    fn acquire(&self) -> Result<Self::Guard<'_>, Denial>;
    fn resolve(&self, guard: &Self::Guard<'_>) -> Result<PeerTask, Denial>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct PeerAccepted {
    pub task: TaskId,
    pub duplicate: bool,
}

/// Local diagnostics only. Never serialize these to the other endpoint.
#[derive(Debug, PartialEq, Eq)]
pub enum PeerError {
    Denied(Denial),
    Conflict,
    Unavailable,
}

impl From<Denial> for PeerError {
    fn from(reason: Denial) -> Self {
        Self::Denied(reason)
    }
}

impl From<PeerCommitError> for PeerError {
    fn from(error: PeerCommitError) -> Self {
        match error {
            PeerCommitError::Denied(reason) => Self::Denied(reason),
            PeerCommitError::Conflict => Self::Conflict,
            PeerCommitError::Invalid => Self::Denied(Denial::InvalidCommand),
            PeerCommitError::Commit(_) => Self::Unavailable,
        }
    }
}

fn same_request(a: &PeerTask, b: &PeerTask) -> bool {
    a.delivery == b.delivery
        && a.scope == b.scope
        && a.parent == b.parent
        && a.title == b.title
        && a.brief == b.brief
}

fn submission(
    state: &BotStream,
    request: &PeerTask,
) -> (Decision<botd_domain::BotEvent>, Vec<botd_domain::BotEvent>) {
    let fact = BotEngineCommand::SubmitTask {
        task: request.task_id(),
        title: request.title.clone(),
        brief: request.brief.clone(),
        project: None,
        after: vec![],
    };
    // A duplicate may already exist even if a fresh decision would fail.
    match state.decide(&fact) {
        Ok(events) => (
            Decision::Accept {
                events: events.clone(),
                effects: vec![],
            },
            events,
        ),
        Err(reason) => (Decision::Reject(reason), vec![]),
    }
}

impl Engine {
    /// Accept on the single writer. Losing the waiter must not lose publication.
    pub async fn accept_peer(
        &self,
        authority: impl PeerAuthority,
    ) -> Result<PeerAccepted, PeerError> {
        let directory = Arc::clone(
            &*self
                .shared
                .bots
                .try_directory()
                .ok_or(Denial::ChangedPolicy)?,
        );
        let request = authority.resolve(&authority.acquire()?)?;
        let target = &request.scope.recipient;
        let Subject::Bot(bot) = target.principal.subject else {
            return Err(Denial::InvalidOrigin.into());
        };
        let identity = &self.shared.identity;
        if request.scope.bots.len() > directory.max_hops().get() as usize {
            return Err(Denial::HopLimit.into());
        }
        if target.address.daemon_name() != identity.daemon()
            || !directory.peer_target(bot, target.address.name())
        {
            return Err(Denial::BotAccess.into());
        }
        let chain: Vec<_> = std::iter::once(&request.scope.person)
            .chain(&request.scope.bots)
            .map(|actor| actor.address.clone())
            .collect();
        let origin = identity.daemon_origin(&chain);
        let shared = Arc::clone(&self.shared);
        self.shared
            .store
            .run(move |store| {
                let state: BotStream = store
                    .read(|r| r.load(bot))
                    .map_err(|_| PeerError::Unavailable)?;
                let before = state.version();
                let task = request.task_id();
                let command = request.local_command();
                let (decision, events) = submission(&state, &request);
                let recorded_at = now();
                let batch = Batch {
                    command,
                    recorded_at,
                    origin: origin.clone(),
                    decision,
                    steps: vec![],
                };
                let committed = store.commit_peer_task(
                    &request,
                    state,
                    batch,
                    || {
                        let current = shared.bots.try_directory().ok_or(Denial::ChangedPolicy)?;
                        if !Arc::ptr_eq(&current, &directory) {
                            return Err(Denial::ChangedPolicy);
                        }
                        Ok((current, authority.acquire()?))
                    },
                    |(_, guard), expected| {
                        let actual = authority.resolve(guard)?;
                        if same_request(&actual, expected) {
                            Ok(())
                        } else {
                            Err(Denial::ChangedPolicy)
                        }
                    },
                )?;
                if !committed.duplicate
                    && let Outcome::Accepted { events: seqs } = committed.outcome
                {
                    stream::publish(
                        &shared,
                        command,
                        recorded_at,
                        &origin,
                        before,
                        seqs.start,
                        events
                            .into_iter()
                            .map(|event| botd_domain::Event::Bot { bot, event })
                            .collect(),
                    );
                }
                Ok(PeerAccepted {
                    task,
                    duplicate: committed.duplicate,
                })
            })
            .await
            .map_err(|_| PeerError::Unavailable)?
    }
}
