//! One receiver-local start. The reservation survives a crash, the right to
//! invoke the adapter does not. Never retry an uncertain invocation.
mod release;
pub(in crate::links) use release::check_summary;
pub use release::{ResultOffer, WorkerRelease, WorkerSummary};

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use super::{CommandId, Decisions, Engine, Origin, PeerError, PeerTask, Review, now};
use crate::links::transport::{WorkerMode, WorkerReview};
use botd_domain::{TaskId, Timestamp, federation::Denial};
use uuid::Uuid;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reservation {
    pub id: CommandId,
    pub at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<ReleaseRecord>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReleaseRecord {
    pub id: CommandId,
    pub at: Timestamp,
}

/// Show this exact request to the local owner before requesting a separate
/// confirmation. Dropping it has no durable effect.
pub struct WorkerOffer {
    journal: Weak<()>,
    review: Review,
    returns: Option<Arc<std::sync::Mutex<crate::links::Registry>>>,
    owner: Origin,
    decision: CommandId,
    id: CommandId,
    task: TaskId,
    until: Instant,
}

impl WorkerOffer {
    /// Display the selected return policy alongside the assignment.
    pub fn mode(&self) -> WorkerMode {
        if self.returns.is_some() {
            WorkerMode::WithReturn
        } else {
            WorkerMode::Local
        }
    }

    pub fn id(&self) -> CommandId {
        self.id
    }

    pub fn request(&self) -> Result<&PeerTask, PeerError> {
        if Instant::now() >= self.until {
            return Err(PeerError::Unavailable);
        }
        self.current()
    }

    // The start deadline applies to dispatch. A completed job has a new,
    // independent deadline for its owner's result review.
    fn current(&self) -> Result<&PeerTask, PeerError> {
        if self.journal.upgrade().is_none() {
            return Err(PeerError::Unavailable);
        }
        self.review.request()
    }
}

/// Non-clonable, in-memory right to attempt one start on the original engine.
pub struct WorkerStart(WorkerOffer);

/// Borrowed only for the duration of one trusted local adapter call. Each
/// use must check access again. No tool, account or return route is provided.
pub struct WorkerJob<'a>(&'a WorkerOffer);

impl WorkerJob<'_> {
    pub fn id(&self) -> CommandId {
        self.0.id
    }

    pub fn request(&self) -> Result<&PeerTask, PeerError> {
        self.0.current()
    }
}

impl Decisions {
    /// The receiver supplies its authenticated local operator and the exact
    /// recorded review UUID. A normal queue review cannot make this offer.
    pub async fn offer_worker(
        &self,
        engine: &Engine,
        by: &Origin,
        decision: CommandId,
        worker: WorkerReview,
    ) -> Result<WorkerOffer, PeerError> {
        let (review, returns) = worker.into_parts();
        let task = review.request()?.task_id();
        self.match_approval(engine, by, task, decision, &review)
            .await?;
        self.make_offer(by, decision, task, review, returns)
    }

    pub(in crate::links) fn offer_queued(
        &self,
        by: &Origin,
        task: TaskId,
        decision: CommandId,
        worker: WorkerReview,
    ) -> Result<WorkerOffer, PeerError> {
        let (review, returns) = worker.into_parts();
        self.match_record(by, task, decision, &review)?;
        self.make_offer(by, decision, task, review, returns)
    }

    fn make_offer(
        &self,
        by: &Origin,
        decision: CommandId,
        task: TaskId,
        review: Review,
        returns: Option<Arc<std::sync::Mutex<crate::links::Registry>>>,
    ) -> Result<WorkerOffer, PeerError> {
        if self.reservation(task)?.is_some() {
            return Err(PeerError::Conflict);
        }
        Ok(WorkerOffer {
            journal: Arc::downgrade(&self.instance),
            review,
            returns,
            owner: by.clone(),
            decision,
            id: CommandId::from_uuid(Uuid::now_v7()),
            task,
            until: Instant::now() + Duration::from_secs(300),
        })
    }

    /// Historical reservation only. Even a lost start must not be retried.
    pub fn reservation(&self, task: TaskId) -> Result<Option<CommandId>, PeerError> {
        Ok(self
            .entries()
            .map_err(|_| PeerError::Unavailable)?
            .iter()
            .find(|e| e.task == task)
            .and_then(|e| e.start.as_ref())
            .map(|r| r.id))
    }

    /// Blocking. The adapter must obtain an explicit, independent answer on
    /// the same authenticated local connection. Never echo the ID automatically.
    pub fn reserve_worker(
        &mut self,
        by: &Origin,
        offer: WorkerOffer,
        confirmation: CommandId,
    ) -> Result<WorkerStart, PeerError> {
        let task = offer.task;
        let check = || -> Result<WorkerStart, PeerError> {
            if by != &offer.owner
                || self.history_only
                || !offer.journal.ptr_eq(&Arc::downgrade(&self.instance))
            {
                return Err(Denial::InvalidOrigin.into());
            }
            if confirmation != offer.id || self.reservation(task)?.is_some() {
                return Err(PeerError::Conflict);
            }
            offer.request()?;
            let mut next = self.state.clone();
            let entry = next
                .entries
                .iter_mut()
                .find(|e| e.task == task && e.review == offer.decision && e.approved)
                .ok_or(PeerError::Conflict)?;
            entry.start = Some(Reservation {
                id: confirmation,
                release: None,
                at: now().map_err(|_| Denial::ClockUnavailable)?,
            });
            next.validate(&self.state.local)
                .map_err(|_| PeerError::Conflict)?;
            self.persist(next, &offer.review, offer.until)
                .map_err(|_| PeerError::Unavailable)?;
            Ok(WorkerStart(offer))
        };
        check()
            .inspect(|_| tracing::info!(%task, %confirmation, "peer worker start reserved"))
            .inspect_err(|reason| tracing::warn!(%task, ?reason, "peer worker reservation refused"))
    }
}

impl WorkerStart {
    /// Consume the reservation, including on failure. No journal, registry
    /// or engine guard is held over the worker's code. Results stay local.
    pub async fn run<T>(
        self,
        engine: &Engine,
        by: &Origin,
        adapter: impl AsyncFnOnce(WorkerJob<'_>) -> T,
    ) -> Result<T, PeerError> {
        self.execute(engine, by, adapter)
            .await
            .map(|(_, result)| result)
    }

    async fn execute<T>(
        self,
        engine: &Engine,
        by: &Origin,
        adapter: impl AsyncFnOnce(WorkerJob<'_>) -> T,
    ) -> Result<(WorkerOffer, T), PeerError> {
        let offer = self.0;
        let id = offer.id;
        let task = offer.task;
        let verify = async {
            offer.request()?;
            tokio::time::timeout(Duration::from_secs(2), offer.review.refresh(engine, by))
                .await
                .map_err(|_| PeerError::Unavailable)??;
            offer.request()?;
            Ok::<(), PeerError>(())
        };
        verify.await.inspect_err(
            |reason| tracing::warn!(%task, %id, ?reason, "peer worker start refused"),
        )?;
        tracing::info!(%task, %id, "dispatching isolated peer worker");
        let result = adapter(WorkerJob(&offer)).await;
        WorkerJob(&offer).request().inspect_err(
            |reason| tracing::warn!(%task, %id, ?reason, "peer worker result withheld"),
        )?;
        Ok((offer, result))
    }
}
