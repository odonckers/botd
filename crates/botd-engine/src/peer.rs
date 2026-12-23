//! Durable acceptance only. No local inbox or runner is authorized by a peer receipt.
mod parent;

use std::sync::{Arc, Weak};

use botd_domain::federation::{Denial, Subject};
use botd_domain::{BotEngineCommand, BotId, BotStream, CommandId, TaskId, TaskPhase};
use botd_store::{Batch, Decision, Outcome, PeerCommitError};
pub use botd_store::{PeerBinding, PeerTask};

use crate::access::Directory;
use crate::{Engine, Shared, now, stream};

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

/// An accepted handoff awaiting a fresh disclosure decision. Keeping a
/// receipt must not keep a stopped engine or its database writer alive.
pub struct PeerReceipt<A> {
    review: PeerReview<A>,
    accepted: PeerAccepted,
}

/// A read-only owner review. This cannot release a task to the runner.
pub struct PeerReview<A> {
    engine: Weak<Shared>,
    directory: Arc<Directory>,
    authority: A,
    request: PeerTask,
}

impl<A: PeerAuthority> PeerReceipt<A> {
    /// Check immediately before writing a reply to the authenticated peer.
    /// Return only the sender's command and the receiver's task. No guard
    /// is held during the write. Retry this check for each new attempt.
    pub fn authorize_reply(&self) -> Result<(CommandId, TaskId), PeerError> {
        Ok((self.review.request()?.delivery.command, self.accepted.task))
    }
}

impl<A: PeerAuthority> PeerReview<A> {
    /// Revalidate immediately before presenting this snapshot to the local owner.
    pub fn request(&self) -> Result<&PeerTask, PeerError> {
        self.with_current(|| ())?;
        Ok(&self.request)
    }

    /// Keep the authority and directory guards for one short local operation.
    /// Never wait on the store, a file sync, another lock or a network peer.
    pub fn with_current<T>(&self, operation: impl FnOnce() -> T) -> Result<T, PeerError> {
        let engine = self.engine.upgrade().ok_or(PeerError::Unavailable)?;
        let actors = engine
            .actors
            .try_lock()
            .map_err(|_| PeerError::Unavailable)?;
        if actors.stopping {
            return Err(PeerError::Unavailable);
        }
        let current = engine.bots.try_directory().ok_or(Denial::ChangedPolicy)?;
        if !Arc::ptr_eq(&current, &self.directory) {
            return Err(Denial::ChangedPolicy.into());
        }
        let guard = self.authority.acquire()?;
        let actual = self.authority.resolve(&guard)?;
        if !same_request(&actual, &self.request) {
            return Err(Denial::ChangedPolicy.into());
        }
        Ok(operation())
    }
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
    a.binding == b.binding
        && a.delivery == b.delivery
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
    fn resolve_peer(
        &self,
        authority: &impl PeerAuthority,
    ) -> Result<(Arc<Directory>, PeerTask, BotId), PeerError> {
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
        Ok((directory, request, bot))
    }

    /// Match a newly authenticated request to already committed, queued work.
    /// This operation cannot accept a fresh delivery or create any effects.
    pub async fn review_peer<A: PeerAuthority>(
        &self,
        authority: A,
    ) -> Result<PeerReview<A>, PeerError> {
        let (directory, request, bot) = self.resolve_peer(&authority)?;
        self.check_queued(bot, request.clone()).await?;
        let review = PeerReview {
            engine: Arc::downgrade(&self.shared),
            directory,
            authority,
            request,
        };
        review.request()?;
        Ok(review)
    }

    /// Only the original engine and the server-authenticated local owner
    /// may refresh a staged review. A paired device is not the local owner.
    pub async fn refresh_peer_review<A: PeerAuthority>(
        &self,
        review: &PeerReview<A>,
        by: &botd_domain::Origin,
    ) -> Result<(), PeerError> {
        if *by != self.identity().local_origin()
            || !Weak::ptr_eq(&review.engine, &Arc::downgrade(&self.shared))
        {
            return Err(Denial::InvalidOrigin.into());
        }
        let request = review.request()?.clone();
        let Subject::Bot(bot) = request.scope.recipient.principal.subject else {
            return Err(Denial::InvalidOrigin.into());
        };
        self.check_queued(bot, request).await?;
        review.request()?;
        Ok(())
    }

    async fn check_queued(&self, bot: BotId, request: PeerTask) -> Result<(), PeerError> {
        self.shared
            .store
            .run(move |store| {
                let task_id = request.task_id();
                let command = request.local_command();
                let state: BotStream = store
                    .read(|r| r.load(bot))
                    .map_err(|_| PeerError::Unavailable)?;
                let task = state
                    .bot()
                    .and_then(|b| b.task(task_id))
                    .ok_or(PeerError::Conflict)?;
                let source = store
                    .peer_source(command, bot, task_id)
                    .map_err(|_| PeerError::Unavailable)?;
                if source.binding.is_none()
                    || source.binding != request.binding
                    || source.delivery != request.delivery
                    || source.scope != request.scope
                    || source.parent != request.parent
                    || source.hops != task.hops()
                    || task.peer_command() != Some(command)
                    || task.title() != request.title
                    || task.brief() != request.brief
                    || task.phase() != TaskPhase::Queued
                    || task.project().is_some()
                    || !task.workers().is_empty()
                    || task.outcome().is_some()
                {
                    return Err(PeerError::Conflict);
                }
                Ok(())
            })
            .await
            .map_err(|_| PeerError::Unavailable)?
    }
    /// Accept on the single writer. Losing the waiter must not lose publication.
    pub async fn accept_peer(
        &self,
        authority: impl PeerAuthority,
    ) -> Result<PeerAccepted, PeerError> {
        Ok(self.accept_peer_for_reply(authority).await?.accepted)
    }

    /// Accept as for [`Self::accept_peer`], retaining the authenticated
    /// request and live authority for [`PeerReceipt::authorize_reply`].
    pub async fn accept_peer_for_reply<A: PeerAuthority>(
        &self,
        authority: A,
    ) -> Result<PeerReceipt<A>, PeerError> {
        let (directory, request, bot) = self.resolve_peer(&authority)?;
        let identity = &self.shared.identity;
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
                Ok(PeerReceipt {
                    review: PeerReview {
                        engine: Arc::downgrade(&shared),
                        directory,
                        authority,
                        request,
                    },
                    accepted: PeerAccepted {
                        task,
                        duplicate: committed.duplicate,
                    },
                })
            })
            .await
            .map_err(|_| PeerError::Unavailable)?
    }
}
