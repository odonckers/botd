//! Staged local operator review. Decisions never start a runner.
use super::decisions::Decisions;
use super::transport::{Incoming, Pending, PreparedReply, Review};
use super::{Binding, Registry};
use botd_domain::{CommandId, Origin, TaskId, federation::Policy};
use botd_engine::{Engine, PeerAccepted, PeerError};
use botd_protocol::{RequestBody, ResponseBody};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use uuid::Uuid;

const LIFETIME: Duration = Duration::from_secs(300);
const LIMIT: usize = 128;

struct Staged {
    review: Review,
    until: Instant,
}

pub(crate) struct Challenge {
    review: CommandId,
    staged: Weak<Staged>,
}

struct Receiver {
    links: Weak<Mutex<Registry>>,
    sender: Binding,
    version: super::Version,
}

struct State {
    receiver: Option<Receiver>,
    journal: Decisions,
    pending: HashMap<TaskId, Arc<Staged>>,
}

impl State {
    fn current(&self, task: TaskId) -> Option<Arc<Staged>> {
        let value = self.pending.get(&task)?;
        (Instant::now() < value.until && self.journal.decision(task).ok()?.is_none())
            .then(|| Arc::clone(value))
    }
}

/// Durable acceptance with a separate local-only staging outcome.
pub struct Admission {
    pub reply: PreparedReply,
    /// Never forward this result to the sender.
    pub staged: Result<TaskId, PeerError>,
}

/// Handle for the trusted receiving service. Drop it before reopening the server.
#[derive(Clone)]
pub struct PeerReviews {
    local: Binding,
    history_only: bool,
    engine: Engine,
    state: Arc<Mutex<State>>,
    operator: Arc<tokio::sync::Mutex<()>>,
}

impl PeerReviews {
    pub(super) fn engine(&self) -> &Engine {
        &self.engine
    }

    pub(super) fn worker_offer(
        &self,
        by: &Origin,
        task: TaskId,
        decision: CommandId,
        worker: super::transport::WorkerReview,
    ) -> Result<super::decisions::WorkerOffer, PeerError> {
        if by != &self.engine.identity().local_origin() {
            return Err(botd_domain::federation::Denial::InvalidOrigin.into());
        }
        let state = self.state.try_lock().map_err(|_| PeerError::Unavailable)?;
        state.journal.offer_queued(by, task, decision, worker)
    }

    pub(super) async fn reserve<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Decisions) -> Result<T, PeerError> + Send + 'static,
    ) -> Result<T, PeerError> {
        let state = self.state.clone();
        tokio::task::spawn_blocking(move || {
            let mut state = state.lock().map_err(|_| PeerError::Unavailable)?;
            operation(&mut state.journal)
        })
        .await
        .map_err(|_| PeerError::Unavailable)?
    }

    pub(super) fn accepts(&self, local: &Binding) -> bool {
        !self.history_only && self.local == *local
    }

    pub(crate) fn new(engine: Engine, journal: Decisions) -> std::io::Result<Self> {
        if &journal.local().name != engine.identity().daemon() {
            return Err(super::invalid(
                "decision journal belongs to a different daemon",
            ));
        }
        let runtime = tokio::runtime::Handle::try_current().map_err(std::io::Error::other)?;
        let local = journal.local().clone();
        let history_only = journal.history_only;
        let state = Arc::new(Mutex::new(State {
            journal,
            receiver: None,
            pending: HashMap::new(),
        }));
        let weak = Arc::downgrade(&state);
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let Some(live) = weak.upgrade() else { break };
                if let Ok(mut state) = live.try_lock() {
                    let now = Instant::now();
                    state.pending.retain(|_, staged| now < staged.until);
                }
            }
        });
        Ok(Self {
            local,
            history_only,
            engine,
            state,
            operator: Arc::default(),
        })
    }

    /// Stop old ingress and rotate its live generation before replacing the
    /// policy or registry. Retry if a decision is being recorded.
    pub fn invalidate(&self) -> Result<(), PeerError> {
        self.state
            .try_lock()
            .map_err(|_| PeerError::Unavailable)?
            .pending
            .clear();
        Ok(())
    }

    /// Commit one authenticated handoff and check its durable queue entry
    /// before staging it. Send the reply independently of the staging outcome.
    pub async fn admit(&self, incoming: Incoming) -> Result<Admission, PeerError> {
        if self.history_only {
            tracing::warn!("peer admission refused on history-only service");
            return Err(PeerError::Unavailable);
        }
        let (reply, review) = incoming
            .commit_for_review(&self.engine, &self.local)
            .await
            .inspect_err(|reason| tracing::warn!(?reason, "peer admission refused"))?;
        let staged = review.and_then(|review| self.stage_verified(review));
        match &staged {
            Ok(task) => tracing::info!(%task,"peer task staged for local review"),
            Err(reason) => tracing::warn!(?reason, "accepted peer task not staged"),
        }
        Ok(Admission { reply, staged })
    }

    pub(super) async fn restage(&self, incoming: Incoming) -> Result<TaskId, PeerError> {
        if self.history_only {
            return Err(PeerError::Unavailable);
        }
        let review = incoming.existing(&self.engine, &self.local).await?;
        self.stage_verified(review)
    }

    /// Accept into this server's queue without asking for or granting execution.
    pub async fn commit(
        &self,
        frame: Pending,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<PeerAccepted, PeerError> {
        if self.history_only {
            return Err(PeerError::Unavailable);
        }
        if links
            .try_lock()
            .map_err(|_| PeerError::Unavailable)?
            .state
            .local
            != self.local
        {
            return Err(PeerError::Conflict);
        }
        frame.commit(&self.engine, links, policy).await
    }

    /// Require a separate, authenticated frame for an existing queued task.
    pub async fn stage(
        &self,
        frame: Pending,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<TaskId, PeerError> {
        if self.history_only {
            return Err(PeerError::Unavailable);
        }
        let review = frame.review(&self.engine, links, policy).await?;
        self.stage_verified(review)
    }

    fn stage_verified(&self, review: Review) -> Result<TaskId, PeerError> {
        let task = review.request()?.task_id();
        let mut state = self.state.try_lock().map_err(|_| PeerError::Unavailable)?;
        if !state.journal.bound_to(review.request()?) {
            return Err(PeerError::Conflict);
        }
        let at = Instant::now();
        state.pending.retain(|_, s| at < s.until);
        if state
            .journal
            .decision(task)
            .map_err(|_| PeerError::Unavailable)?
            .is_some()
        {
            return Err(PeerError::Conflict);
        }
        if let Some(existing) = state.pending.get(&task) {
            if existing.review.request().is_ok() {
                return Ok(task);
            }
        } else if state.pending.len() >= LIMIT {
            return Err(PeerError::Unavailable);
        }
        state.pending.insert(
            task,
            Arc::new(Staged {
                review,
                until: at + LIFETIME,
            }),
        );
        Ok(task)
    }

    fn history(&self, by: &Origin, task: TaskId) -> Option<Result<ResponseBody, ()>> {
        if by != &self.engine.identity().local_origin() || task.as_uuid().is_nil() {
            return None;
        }
        let Ok(state) = self.state.try_lock() else {
            return Some(Err(()));
        };
        match state.journal.recorded(task, by.author()) {
            Ok(Some(entry)) => Some(Ok(ResponseBody::PeerDecisionStatus {
                task,
                review: entry.review,
                approved: entry.approved,
                at: entry.at,
            })),
            Ok(None) => None,
            Err(_) => Some(Err(())),
        }
    }

    pub(super) fn attach_receiver(
        &self,
        links: &Arc<Mutex<Registry>>,
        policy: &Policy,
    ) -> std::io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| super::invalid("receiver unavailable"))?;
        if state.receiver.is_some() || !self.accepts(&Binding::from(&policy.route.to)) {
            return Err(super::invalid("receiver already attached or mismatched"));
        }
        state.receiver = Some(Receiver {
            links: Arc::downgrade(links),
            sender: Binding::from(&policy.route.from),
            version: super::Version {
                enrollment: policy.enrollment,
                revision: policy.revision,
            },
        });
        Ok(())
    }

    // Called on a blocking worker. Take the same lock order as decision
    // publication so no outstanding prompt survives a successful revoke.
    fn revoke(&self, body: RequestBody) -> Option<Result<ResponseBody, ()>> {
        let RequestBody::RevokePeerLink {
            receiver_name,
            receiver_issuer,
            receiver_key,
            sender_name,
            sender_issuer,
            sender_key,
            enrollment,
            revision,
        } = body
        else {
            return None;
        };
        let mut state = self.state.lock().ok()?;
        let target = state.receiver.as_ref()?;
        if self.local.name.to_string() != receiver_name
            || self.local.issuer.to_string() != receiver_issuer
            || self.local.key != receiver_key
            || target.sender.name.to_string() != sender_name
            || target.sender.issuer.to_string() != sender_issuer
            || target.sender.key != sender_key
            || target.version.enrollment.to_string() != enrollment
            || target.version.revision.get() != revision
        {
            return None;
        }
        let links = target.links.upgrade()?;
        let mut registry = links.lock().ok()?;
        let sender = target.sender.authority();
        if registry.state.local != self.local || registry.version(&sender) != Some(target.version) {
            return None;
        }
        let result = registry.revoke(&sender, target.version);
        drop(registry);
        state.pending.clear();
        state.receiver = None;
        if result.is_err() {
            tracing::warn!(%enrollment, revision, "peer revocation unconfirmed");
            return Some(Err(()));
        }
        tracing::info!(%enrollment, revision, "peer enrollment revoked");
        Some(Ok(ResponseBody::PeerLinkRevoked {
            enrollment,
            revision,
        }))
    }

    async fn revoke_local(&self, body: RequestBody) -> Option<Result<ResponseBody, ()>> {
        if self.history_only {
            return None;
        }
        let desk = self.clone();
        let result = tokio::task::spawn_blocking(move || desk.revoke(body))
            .await
            .unwrap_or(Some(Err(())));
        if result.is_none() {
            tracing::warn!("peer revocation refused");
        }
        result
    }

    pub(crate) async fn answer(
        &self,
        by: &Origin,
        body: RequestBody,
        slot: &mut Option<Challenge>,
    ) -> Option<Result<ResponseBody, ()>> {
        if by != &self.engine.identity().local_origin() {
            return None;
        }
        if matches!(body, RequestBody::RevokePeerLink { .. }) {
            return self.revoke_local(body).await;
        }
        // Consume challenges before waiting, except for read-only history.
        let previous = if matches!(body, RequestBody::ReadPeerDecision { .. }) {
            None
        } else {
            slot.take()
        };
        // Avoid conflicting try_locks between local clients. Revocation bypasses
        // this queue and all authority and lifetime checks happen after waiting.
        let turn =
            tokio::time::timeout(Duration::from_secs(10), self.operator.clone().lock_owned())
                .await
                .ok()?;

        if let RequestBody::ReadPeerDecision { task } = body {
            return self.history(by, task);
        }
        let task = match &body {
            RequestBody::ReviewPeerTask { task } | RequestBody::DecidePeerTask { task, .. } => {
                *task
            }
            _ => return None,
        };
        let staged = self.state.try_lock().ok()?.current(task)?;
        staged.review.refresh(&self.engine, by).await.ok()?;
        match body {
            RequestBody::ReviewPeerTask { .. } => {
                let state = self.state.try_lock().ok()?;
                if !Arc::ptr_eq(&state.current(task)?, &staged) {
                    return None;
                }
                let work = staged.review.request().ok()?;
                let review = CommandId::from_uuid(Uuid::now_v7());
                *slot = Some(Challenge {
                    review,
                    staged: Arc::downgrade(&staged),
                });
                let from = std::iter::once(&work.scope.person)
                    .chain(&work.scope.bots)
                    .map(|actor| actor.address.clone())
                    .collect();
                Some(Ok(ResponseBody::PeerTaskReview {
                    task,
                    review,
                    from,
                    recipient: work.scope.recipient.address.clone(),
                    parent: work.parent,
                    title: work.title.clone(),
                    brief: work.brief.clone(),
                }))
            }
            RequestBody::DecidePeerTask {
                review, approve, ..
            } => {
                let challenge = previous?;
                if review != challenge.review || !Arc::ptr_eq(&challenge.staged.upgrade()?, &staged)
                {
                    return None;
                }
                let state = Arc::clone(&self.state);
                let owner = by.author().clone();
                tokio::task::spawn_blocking(move || {
                    let _turn = turn;
                    let mut state = state.lock().ok()?;
                    if !Arc::ptr_eq(&state.current(task)?, &staged) {
                        return None;
                    }
                    let result = state.journal.record(
                        &staged.review, &owner, review, approve, staged.until,
                    );
                    if let Err(error) = result {
                        tracing::warn!(%task, %review, %owner, %error, "peer task decision unconfirmed");
                        return if error.kind() == std::io::ErrorKind::PermissionDenied
                            && state.journal.decision(task).is_ok()
                        {
                            None
                        } else {
                            Some(Err(()))
                        };
                    }
                    state.pending.remove(&task);
                    tracing::info!(%task, %review, %owner, approved = approve, "peer task operator decision recorded");
                    Some(Ok(ResponseBody::PeerTaskDecision { task, approved: approve }))
                })
                .await
                .unwrap_or(Some(Err(())))
            }
            _ => None,
        }
    }
}
