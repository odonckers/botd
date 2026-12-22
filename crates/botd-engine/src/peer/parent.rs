//! Local evidence for an operator handing off work from a direct task.
use std::sync::Arc;

use botd_domain::federation::{Action, Denial, Scope, Subject};
use botd_domain::{
    BotEvent, BotId, BotStream, Event, Origin, StreamId, StreamVersion, Task, TaskId,
};
use botd_store::{MAX_PAGE, Outcome, Reader, StoreError};

use super::PeerError;
use crate::{Engine, effects};

impl Engine {
    /// Check the local parent at one store snapshot. The sender must separately
    /// verify the issuer, person UUID, route and live grants before dispatch.
    pub async fn check_peer_parent(
        &self,
        by: &Origin,
        parent: TaskId,
        scope: &Scope,
    ) -> Result<(), PeerError> {
        let identity = self.identity();
        if *by != identity.local_origin()
            || parent.as_uuid().is_nil()
            || scope.action != Action::HandOff
            || scope.person.address != *identity.owner()
        {
            return Err(Denial::InvalidOrigin.into());
        }
        let [actor] = scope.bots.as_slice() else {
            return Err(Denial::InvalidOrigin.into());
        };
        scope.validate_path(
            scope.person.principal.issuer,
            identity.daemon(),
            scope.recipient.principal.issuer,
            scope.recipient.address.daemon_name(),
        )?;
        let Subject::Bot(bot) = actor.principal.subject else {
            return Err(Denial::InvalidOrigin.into());
        };
        if self.shared.stopping() {
            return Err(PeerError::Unavailable);
        }
        let directory = self.directory();
        if directory.max_hops().is_zero() {
            return Err(Denial::HopLimit.into());
        }
        if !directory.peer_target(bot, actor.address.name()) {
            return Err(Denial::BotAccess.into());
        }
        let owner = by.clone();
        let name = actor.address.name().to_owned();
        let valid = self
            .read(move |reader| {
                let state: BotStream = reader.load(bot)?;
                let Some(active) = state.bot() else {
                    return Ok(false);
                };
                if active.is_removed()
                    || active.standing().is_none()
                    || active.name().as_str() != name
                {
                    return Ok(false);
                }
                let Ok(task) = active.open_task(parent) else {
                    return Ok(false);
                };
                if task.parent().is_some()
                    || task.handed_from().is_some()
                    || task.peer_command().is_some()
                    || !task.hops().is_zero()
                    || task.outcome().is_some()
                {
                    return Ok(false);
                }
                submitted_by(reader, bot, task, &owner)
            })
            .await
            .map_err(|_| PeerError::Unavailable)?;
        if self.shared.stopping() || !Arc::ptr_eq(&directory, &self.directory()) {
            return Err(Denial::ChangedPolicy.into());
        }
        if !valid {
            return Err(Denial::InvalidOrigin.into());
        }
        Ok(())
    }
}

/// The first event about the task must be a direct submission. Never infer
/// ownership from a later edit, a tool's acting chain or a legacy NULL origin.
fn submitted_by(
    reader: &mut Reader<'_>,
    bot: BotId,
    task: &Task,
    owner: &Origin,
) -> Result<bool, StoreError> {
    let stream = StreamId::Bot(bot);
    let mut after = StreamVersion(0);
    loop {
        let page = reader.stream_events(stream, after, MAX_PAGE)?;
        if page.is_empty() {
            return Ok(false);
        }
        for recorded in page {
            if recorded.version != after.next() {
                return Ok(false);
            }
            after = recorded.version;
            let Event::Bot { bot: id, event } = recorded.event else {
                return Ok(false);
            };
            if id != bot {
                return Ok(false);
            }
            if event.task() != Some(task.id()) {
                continue;
            }
            let BotEvent::TaskSubmitted {
                title,
                brief,
                project,
                ..
            } = event
            else {
                return Ok(false);
            };
            if recorded.origin.as_ref() != Some(owner)
                || recorded.recorded_at != task.created_at()
                || recorded.command.as_uuid().is_nil()
                || effects::is_derived(recorded.command)
                || task.title() != title
                || task.brief() != brief
                || task.project() != project
            {
                return Ok(false);
            }
            let Some(receipt) = reader.receipt(recorded.command)? else {
                return Ok(false);
            };
            return Ok(receipt.stream == stream
                && receipt.recorded_at == recorded.recorded_at
                && matches!(receipt.outcome, Outcome::Accepted { events }
                    if events.start == recorded.sequence && events.contains(&recorded.sequence)));
        }
    }
}
