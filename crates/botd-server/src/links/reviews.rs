//! Staged local operator review. Decisions never start a runner.
use super::Registry;
use super::decisions::Decisions;
use super::transport::{Pending, Review, now};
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

struct State {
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

/// Handle for the trusted receiving service. Drop it before reopening the server.
#[derive(Clone)]
pub struct PeerReviews {
    engine: Engine,
    state: Arc<Mutex<State>>,
}

impl PeerReviews {
    pub(crate) fn new(engine: Engine, journal: Decisions) -> Self {
        Self {
            engine,
            state: Arc::new(Mutex::new(State {
                journal,
                pending: HashMap::new(),
            })),
        }
    }

    /// Accept into this server's queue without asking for or granting execution.
    pub async fn commit(
        &self,
        frame: Pending,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<PeerAccepted, PeerError> {
        frame.commit(&self.engine, links, policy).await
    }

    /// Require a separate, authenticated frame for an existing queued task.
    pub async fn stage(
        &self,
        frame: Pending,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<TaskId, PeerError> {
        let review = frame.review(&self.engine, links, policy).await?;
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

    pub(crate) async fn answer(
        &self,
        by: &Origin,
        body: RequestBody,
        slot: &mut Option<Challenge>,
    ) -> Option<ResponseBody> {
        let previous = slot.take();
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
                Some(ResponseBody::PeerTaskReview {
                    task,
                    review,
                    from,
                    recipient: work.scope.recipient.address.clone(),
                    parent: work.parent,
                    title: work.title.clone(),
                    brief: work.brief.clone(),
                })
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
                    let mut state = state.lock().ok()?;
                    if !Arc::ptr_eq(&state.current(task)?, &staged) {
                        return None;
                    }
                    let work = staged.review.request().ok()?;
                    state.journal.record(work, &owner, review, approve, now().ok()?).ok()?;
                    state.pending.remove(&task);
                    tracing::info!(%task, %review, %owner, approved = approve, "peer task operator decision recorded");
                    Some(ResponseBody::PeerTaskDecision { task, approved: approve })
                }).await.ok()?
            }
            _ => None,
        }
    }
}
