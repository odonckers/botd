//! Opt-in sender admission for one receiver-approved summary.
use super::{
    Action, Attempt, Binding, CommandId, Entry, FILE, Handoff, HashSet, NonZeroU64, Outbox,
    PeerTask, Policy, Uuid, invalid, io, now,
};
use crate::links::{Version, replace_checked};
use botd_domain::{Origin, federation::Denial};
use botd_engine::{Engine, PeerBinding, PeerError};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reservation {
    start: CommandId,
    release: CommandId,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReturnPath {
    enrollment: Uuid,
    revision: NonZeroU64,
    pub(super) reservation: Option<Reservation>,
}

impl ReturnPath {
    pub(super) fn validate(&self, entry: &Entry, seen: &mut HashSet<CommandId>) -> io::Result<()> {
        if self.enrollment.is_nil()
            || entry.work.parent.is_none()
            || self.reservation.is_some_and(|r| {
                entry.confirmed.is_none()
                    || [r.start, r.release]
                        .into_iter()
                        .any(|id| id.as_uuid().is_nil() || id == entry.command || !seen.insert(id))
            })
        {
            return Err(invalid("invalid return path"));
        }
        Ok(())
    }
}

pub(super) fn check_accept(policy: &Policy, a: &Attempt<'_>) -> io::Result<()> {
    let mut scope = a.scope.clone();
    scope.action = Action::AcceptResult;
    policy
        .admit(&Attempt {
            scope: &scope,
            now: now()?,
            ..a.clone()
        })
        .map_err(|_| io::ErrorKind::PermissionDenied)?;
    Ok(())
}

impl Outbox {
    pub(in crate::links) fn check_dispatch(
        &self,
        policy: &Policy,
        attempt: &Attempt<'_>,
        receiver: Option<Version>,
    ) -> io::Result<()> {
        if receiver.is_some() {
            check_accept(policy, attempt)?;
        }
        if let Some(entry) = self
            .entries()?
            .iter()
            .find(|e| e.command == attempt.command)
        {
            let original = entry.return_path.as_ref().map(|path| Version {
                enrollment: path.enrollment,
                revision: path.revision,
            });
            if original != receiver
                || (original.is_some()
                    && (entry.enrollment != attempt.enrollment
                        || entry.revision != attempt.revision))
            {
                return Err(invalid("pending result route changed"));
            }
        }
        Ok(())
    }

    /// The trusted operator pins the receiver version separately from the
    /// sender's local policy. This must happen before the first transmission.
    pub fn enqueue_for_result(
        &mut self,
        policy: &Policy,
        a: &Attempt<'_>,
        work: &Handoff,
        receiver: Version,
    ) -> io::Result<()> {
        if work.parent.is_none() || receiver.enrollment.is_nil() {
            return Err(invalid("missing parent or receiver enrollment"));
        }
        check_accept(policy, a)?;
        self.approve(
            policy,
            a,
            work,
            false,
            Some(ReturnPath {
                enrollment: receiver.enrollment,
                revision: receiver.revision,
                reservation: None,
            }),
        )
    }

    /// A spent attempt does not prove the operator saw the result.
    pub fn result_reservation(&self, command: CommandId) -> io::Result<Option<CommandId>> {
        Ok(self
            .entries()?
            .iter()
            .find(|e| e.command == command)
            .and_then(|e| e.return_path.as_ref()?.reservation)
            .map(|r| r.release))
    }
}

impl Entry {
    fn authorize_result(
        &self,
        local: &Binding,
        policy: &Policy,
        generation: Uuid,
    ) -> Result<(), PeerError> {
        if Binding::from(&policy.route.from) != *local || Binding::from(&policy.route.to) != self.to
        {
            return Err(Denial::UnboundRoute.into());
        }
        let a = Attempt {
            command: self.command,
            route: &policy.route,
            scope: &self.scope,
            enrollment: self.enrollment,
            revision: self.revision,
            generation,
            hops: self.hops,
            now: now().map_err(|_| Denial::ClockUnavailable)?,
        };
        policy.admit(&a)?;
        let mut scope = self.scope.clone();
        scope.action = Action::AcceptResult;
        policy.admit(&Attempt { scope: &scope, ..a })?;
        Ok(())
    }

    fn match_request(&self, local: &Binding, request: &PeerTask) -> Result<(), PeerError> {
        let path = self.return_path.as_ref().ok_or(Denial::LinkAccess)?;
        let binding = PeerBinding {
            sender_key: local.key,
            receiver_key: self.to.key,
            enrollment: path.enrollment,
            revision: path.revision,
        };
        if path.reservation.is_some()
            || self.confirmed != Some(request.task_id())
            || request.delivery.issuer != local.issuer
            || request.binding != Some(binding)
            || request.scope != self.scope
            || request.parent != self.work.parent
            || request.title != self.work.title
            || request.brief != self.work.brief
        {
            return Err(PeerError::Conflict);
        }
        Ok(())
    }
}

/// The trusted sender supplies its original locked outbox, running engine,
/// authenticated local owner and live policy. Rotate generation on any change.
pub struct ResultIntake<'a> {
    pub outbox: &'a mut Outbox,
    pub engine: &'a Engine,
    pub owner: &'a Origin,
    pub policy: Arc<Mutex<Policy>>,
}

impl ResultIntake<'_> {
    async fn parent(&self, entry: &Entry) -> Result<(), PeerError> {
        let parent = entry.work.parent.ok_or(PeerError::Conflict)?;
        tokio::time::timeout(
            Duration::from_secs(2),
            self.engine
                .check_peer_parent(self.owner, parent, &entry.scope),
        )
        .await
        .map_err(|_| PeerError::Unavailable)?
    }

    /// Reconstruct from the confirmed outbox, never from a peer's claims.
    pub(in crate::links) async fn target(
        &self,
        command: CommandId,
    ) -> Result<(PeerTask, Uuid), PeerError> {
        let local = &self.outbox.state.local;
        let entry = self
            .outbox
            .entries()
            .map_err(|_| PeerError::Unavailable)?
            .iter()
            .find(|e| e.command == command)
            .ok_or(PeerError::Conflict)?;
        let path = entry.return_path.as_ref().ok_or(Denial::LinkAccess)?;
        let request = PeerTask {
            binding: Some(PeerBinding {
                sender_key: local.key,
                receiver_key: entry.to.key,
                enrollment: path.enrollment,
                revision: path.revision,
            }),
            delivery: botd_domain::federation::Delivery {
                issuer: local.issuer,
                command,
            },
            scope: entry.scope.clone(),
            parent: entry.work.parent,
            title: entry.work.title.clone(),
            brief: entry.work.brief.clone(),
        };
        entry.match_request(local, &request)?;
        let generation = {
            let policy = self.policy.try_lock().map_err(|_| PeerError::Unavailable)?;
            let generation = policy.generation;
            entry.authorize_result(local, &policy, generation)?;
            generation
        };
        self.parent(entry).await?;
        let policy = self.policy.try_lock().map_err(|_| PeerError::Unavailable)?;
        entry.authorize_result(local, &policy, generation)?;
        Ok((request, generation))
    }

    pub(in crate::links) async fn reserve(
        &mut self,
        request: &PeerTask,
        start: CommandId,
        release: CommandId,
        expected: Option<Uuid>,
    ) -> Result<Uuid, PeerError> {
        let index = self
            .outbox
            .entries()
            .map_err(|_| PeerError::Unavailable)?
            .iter()
            .position(|e| e.command == request.delivery.command)
            .ok_or(PeerError::Conflict)?;
        let state = &self.outbox.state;
        let entry = &state.entries[index];
        entry.match_request(&state.local, request)?;
        let generation = {
            let policy = self.policy.try_lock().map_err(|_| PeerError::Unavailable)?;
            entry.authorize_result(&state.local, &policy, expected.unwrap_or(policy.generation))?;
            policy.generation
        };
        self.parent(entry).await?;
        let mut next = state.clone();
        next.entries[index]
            .return_path
            .as_mut()
            .ok_or(PeerError::Conflict)?
            .reservation = Some(Reservation { start, release });
        let directory = self
            .outbox
            .directory
            .try_clone()
            .map_err(|_| PeerError::Unavailable)?;
        let policy = self.policy.clone();
        // A dropped future cannot prove whether the replacement happened.
        self.outbox.healthy = false;
        self.outbox.state = tokio::task::spawn_blocking(move || -> io::Result<_> {
            next.validate(&next.local)?;
            replace_checked(&directory, FILE, &next.encode()?, |publish| {
                let guard = policy
                    .try_lock()
                    .map_err(|_| io::ErrorKind::PermissionDenied)?;
                next.entries[index]
                    .authorize_result(&next.local, &guard, generation)
                    .map_err(|_| io::ErrorKind::PermissionDenied)?;
                publish()
            })?;
            Ok(next)
        })
        .await
        .map_err(|_| PeerError::Unavailable)?
        .map_err(|_| PeerError::Unavailable)?;
        self.outbox.healthy = true;
        Ok(generation)
    }

    pub(in crate::links) async fn confirm(
        &self,
        command: CommandId,
        generation: Uuid,
    ) -> Result<(), PeerError> {
        let entry = self
            .outbox
            .entries()
            .map_err(|_| PeerError::Unavailable)?
            .iter()
            .find(|e| e.command == command)
            .ok_or(PeerError::Conflict)?;
        self.parent(entry).await?;
        let policy = self.policy.try_lock().map_err(|_| PeerError::Unavailable)?;
        entry.authorize_result(&self.outbox.state.local, &policy, generation)?;
        Ok(())
    }

    pub(in crate::links) async fn display(
        self,
        command: CommandId,
        generation: Uuid,
        show: impl FnOnce() -> Result<(), PeerError>,
    ) -> Result<(), PeerError> {
        self.confirm(command, generation).await?;
        show()
    }
}
