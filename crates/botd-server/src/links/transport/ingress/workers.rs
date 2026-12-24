//! Trusted host API. No frame, review command or receipt calls these methods.
use super::{Arc, Ingress, Route, TcpStream, Weak};
use crate::links::decisions::{ResultOffer, WorkerJob, WorkerOffer, WorkerRelease, WorkerStart};
use crate::links::transport::WorkerMode;
use botd_domain::{CommandId, Origin, TaskId, federation::Denial};
use botd_engine::PeerError;
use std::time::Duration;

/// Live receiver access for a trusted local service. The service authenticates
/// its operator, limits connections, isolates the worker and obtains each
/// confirmation separately. A handle cannot keep a listener or journal open.
#[derive(Clone)]
pub struct WorkerDesk(Weak<Route>);

impl Ingress {
    /// Take before running the listener. Usable only during the run.
    pub fn workers(&self) -> WorkerDesk {
        WorkerDesk(Arc::downgrade(&self.route))
    }
}

impl WorkerDesk {
    fn route(&self, by: &Origin) -> Result<Arc<Route>, PeerError> {
        let route = self.0.upgrade().ok_or(PeerError::Unavailable)?;
        if route.live.get().and_then(Weak::upgrade).is_none() {
            return Err(PeerError::Unavailable);
        }
        if by != &route.desk.engine().identity().local_origin() {
            return Err(Denial::InvalidOrigin.into());
        }
        Ok(route)
    }

    /// Compare a fresh handoff on a separate socket to the owner's selection.
    /// No admission, receipt, execution or result disclosure. Render the exact
    /// request, mode and fresh start ID as inert data to the local owner.
    pub async fn offer(
        &self,
        by: &Origin,
        task: TaskId,
        decision: CommandId,
        mode: WorkerMode,
        socket: TcpStream,
    ) -> Result<WorkerOffer, PeerError> {
        let route = self.route(by)?;
        let (pending, digest) = route
            .endpoint
            .read_worker(socket, &route.sender, &route.links, route.generation)
            .await
            .map_err(|_| PeerError::Unavailable)?;
        let live = route.live.get().ok_or(PeerError::Unavailable)?.clone();
        let worker = tokio::time::timeout(
            Duration::from_secs(2),
            pending.worker(
                route.desk.engine(),
                route.links.clone(),
                route.policy.clone(),
                mode,
                Some(live),
            ),
        )
        .await
        .map_err(|_| PeerError::Unavailable)??;
        worker.check_assignment(&digest, &route.sender, &route.endpoint)?;
        route.desk.worker_offer(by, task, decision, worker)
    }

    /// Require a new confirmation on the original authenticated local
    /// connection. A lost response may mean the reservation is spent.
    pub async fn reserve_worker(
        &self,
        by: &Origin,
        offer: WorkerOffer,
        confirmation: CommandId,
    ) -> Result<WorkerStart, PeerError> {
        let route = self.route(by)?;
        let owner = by.clone();
        route
            .desk
            .reserve(move |journal| journal.reserve_worker(&owner, offer, confirmation))
            .await
    }

    /// Consume one start in an isolated adapter. Keep the result local.
    pub async fn run<T>(
        &self,
        by: &Origin,
        start: WorkerStart,
        adapter: impl AsyncFnOnce(WorkerJob<'_>) -> T,
    ) -> Result<T, PeerError> {
        let route = self.route(by)?;
        start.run(route.desk.engine(), by, adapter).await
    }

    /// Only a return-enabled start can propose a summary for local review.
    pub async fn run_for_return(
        &self,
        by: &Origin,
        start: WorkerStart,
        adapter: impl AsyncFnOnce(WorkerJob<'_>) -> Result<String, PeerError>,
    ) -> Result<ResultOffer, PeerError> {
        let route = self.route(by)?;
        start.run_for_return(route.desk.engine(), by, adapter).await
    }

    /// Spend a separate owner confirmation for the exact reviewed summary.
    pub async fn reserve_release(
        &self,
        by: &Origin,
        offer: ResultOffer,
        confirmation: CommandId,
    ) -> Result<WorkerRelease, PeerError> {
        let route = self.route(by)?;
        let owner = by.clone();
        route
            .desk
            .reserve(move |journal| journal.reserve_release(&owner, offer, confirmation))
            .await
    }

    /// One immediate attempt on a fresh socket from the original sender.
    pub async fn send_once(
        &self,
        by: &Origin,
        release: WorkerRelease,
        socket: TcpStream,
    ) -> Result<(), PeerError> {
        let route = self.route(by)?;
        release
            .send_once(
                route.desk.engine(),
                by,
                socket,
                &route.endpoint,
                &route.sender,
            )
            .await
    }
}
