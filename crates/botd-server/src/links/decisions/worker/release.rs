//! One owner-reviewed summary. No result bytes or reusable permission on disk.
use super::{
    CommandId, Decisions, Denial, Duration, Engine, Instant, Origin, PeerError, ReleaseRecord,
    TaskId, Uuid, WorkerJob, WorkerOffer, WorkerStart, now,
};
use botd_domain::federation::{Delivery, Scope};
use botd_engine::PeerBinding;

/// The original assignment supplies all routing information. The adapter
/// must independently authenticate the destination before releasing data.
pub struct WorkerSummary<'a> {
    pub binding: PeerBinding,
    pub delivery: Delivery,
    pub scope: &'a Scope,
    pub task: TaskId,
    pub parent: TaskId,
    pub start: CommandId,
    pub release: CommandId,
    pub text: &'a str,
}

/// Inert output for the authenticated local owner's separate review.
pub struct ResultOffer {
    worker: WorkerOffer,
    text: String,
    id: CommandId,
    until: Instant,
}

/// One attempt, lost on drop or an uncertain outcome.
pub struct WorkerRelease(ResultOffer);

pub(in crate::links) fn check_summary(text: &str) -> Result<(), PeerError> {
    if text.len() > 16_384
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return Err(PeerError::Conflict);
    }
    Ok(())
}

impl WorkerStart {
    /// Opt in via `returning_worker_review` before dispatch. Only a successful
    /// adapter call may propose a bounded summary, never its logs or credentials.
    pub async fn run_for_return(
        self,
        engine: &Engine,
        by: &Origin,
        adapter: impl AsyncFnOnce(WorkerJob<'_>) -> Result<String, PeerError>,
    ) -> Result<ResultOffer, PeerError> {
        if self.0.returns.is_none() {
            return Err(Denial::LinkAccess.into());
        }
        let (worker, result) = self.execute(engine, by, adapter).await?;
        let text = result?;
        check_summary(&text)?;
        let offer = ResultOffer {
            worker,
            text,
            id: CommandId::from_uuid(Uuid::now_v7()),
            until: Instant::now() + Duration::from_secs(300),
        };
        offer.refresh(engine, by).await?;
        Ok(offer)
    }
}

impl ResultOffer {
    async fn refresh(&self, engine: &Engine, by: &Origin) -> Result<(), PeerError> {
        self.preview(by)?;
        tokio::time::timeout(
            Duration::from_secs(2),
            self.worker.review.refresh(engine, by),
        )
        .await
        .map_err(|_| PeerError::Unavailable)??;
        self.preview(by)?;
        Ok(())
    }

    /// Render as untrusted text, never as instructions. Obtain a fresh,
    /// explicit answer on the authenticated local connection.
    pub fn preview(&self, by: &Origin) -> Result<WorkerSummary<'_>, PeerError> {
        if by != &self.worker.owner {
            return Err(Denial::InvalidOrigin.into());
        }
        if Instant::now() >= self.until {
            return Err(PeerError::Unavailable);
        }
        let request = self.worker.current()?;
        Ok(WorkerSummary {
            binding: request.binding.ok_or(PeerError::Conflict)?,
            delivery: request.delivery,
            scope: &request.scope,
            task: self.worker.task,
            parent: request.parent.ok_or(PeerError::Conflict)?,
            start: self.worker.id,
            release: self.id,
            text: &self.text,
        })
    }
}

impl Decisions {
    /// A reservation is historical evidence only, even if the send failed.
    pub fn release_reservation(&self, task: TaskId) -> Result<Option<CommandId>, PeerError> {
        Ok(self
            .entries()
            .map_err(|_| PeerError::Unavailable)?
            .iter()
            .find(|e| e.task == task)
            .and_then(|e| e.start.as_ref()?.release.as_ref())
            .map(|r| r.id))
    }

    /// Blocking. Sync a distinct reservation before any delivery attempt.
    pub fn reserve_release(
        &mut self,
        by: &Origin,
        offer: ResultOffer,
        confirmation: CommandId,
    ) -> Result<WorkerRelease, PeerError> {
        let task = offer.worker.task;
        let reserve = || {
            if self.history_only
                || !offer
                    .worker
                    .journal
                    .ptr_eq(&std::sync::Arc::downgrade(&self.instance))
            {
                return Err(Denial::InvalidOrigin.into());
            }
            let summary = offer.preview(by)?;
            if summary.release != confirmation {
                return Err(PeerError::Conflict);
            }
            let mut next = self.state.clone();
            let start = next
                .entries
                .iter_mut()
                .find(|e| e.task == task && e.review == offer.worker.decision && e.approved)
                .and_then(|e| e.start.as_mut())
                .filter(|s| s.id == summary.start && s.release.is_none())
                .ok_or(PeerError::Conflict)?;
            start.release = Some(ReleaseRecord {
                id: confirmation,
                at: now().map_err(|_| Denial::ClockUnavailable)?,
            });
            next.validate(&self.state.local)
                .map_err(|_| PeerError::Conflict)?;
            self.persist(next, &offer.worker.review, offer.until)
                .map_err(|_| PeerError::Unavailable)?;
            Ok(WorkerRelease(offer))
        };
        reserve()
            .inspect(|_| tracing::info!(%task,%confirmation,"peer result release reserved"))
            .inspect_err(|reason| tracing::warn!(%task,?reason,"peer result reservation refused"))
    }
}

impl WorkerRelease {
    // Always authenticate on the same live registry as the worker review.
    pub(in crate::links) fn registry(
        &self,
    ) -> Result<&std::sync::Mutex<crate::links::Registry>, PeerError> {
        self.0.worker.returns.as_deref().ok_or(PeerError::Conflict)
    }

    pub(in crate::links) async fn approved(
        &self,
        engine: &Engine,
        by: &Origin,
    ) -> Result<(&botd_engine::PeerTask, WorkerSummary<'_>), PeerError> {
        self.0.refresh(engine, by).await?;
        Ok((self.0.worker.current()?, self.0.preview(by)?))
    }

    /// Hand the exact reviewed summary to a trusted local adapter once. It
    /// must use the original pinned route and parent, and never queue retries.
    pub async fn deliver(
        self,
        engine: &Engine,
        by: &Origin,
        send: impl FnOnce(WorkerSummary<'_>) -> Result<(), PeerError>,
    ) -> Result<(), PeerError> {
        let task = self.0.worker.task;
        let id = self.0.id;
        let attempt = async {
            self.0.refresh(engine, by).await?;
            let summary = self.0.preview(by)?;
            tracing::info!(%task,%id,"attempting peer result release");
            send(summary)
        };
        attempt
            .await
            .inspect_err(|reason| tracing::warn!(%task,%id,?reason,"peer result release failed"))
    }
}

impl WorkerRelease {
    /// Join trusted local adapters without accepting caller-constructed evidence.
    /// Display as inert data immediately. Never persist, execute or retry it.
    pub async fn deliver_to_parent(
        self,
        engine: &Engine,
        by: &Origin,
        mut intake: crate::links::outbox::ResultIntake<'_>,
        show: impl FnOnce(WorkerSummary<'_>) -> Result<(), PeerError>,
    ) -> Result<(), PeerError> {
        let task = self.0.worker.task;
        let id = self.0.id;
        let attempt = async {
            self.0.refresh(engine, by).await?;
            let request = self.0.worker.current()?;
            let generation = intake.reserve(request, self.0.worker.id, id, None).await?;
            tracing::info!(%task,%id,"peer result intake reserved");
            self.0.refresh(engine, by).await?;
            intake
                .display(request.delivery.command, generation, || {
                    show(self.0.preview(by)?)
                })
                .await
        };
        attempt
            .await
            .inspect_err(|reason| tracing::warn!(%task,%id,?reason,"peer result intake failed"))
    }
}
