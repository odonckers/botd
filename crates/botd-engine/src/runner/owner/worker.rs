//! Recheck the durable assignment and both local origins before opening a child.
use super::{EventRef, ProfileId, Runner, ThreadRole};
use botd_domain::{BotStream, PermissionMode, ThreadStream};
use botd_harness::TurnInput;

impl Runner {
    pub(super) async fn check_worker(
        &self,
        profile: &ProfileId,
        role: ThreadRole,
        input: &TurnInput,
    ) -> Result<bool, crate::EngineError> {
        let ThreadRole::Worker { bot, task, parent } = role else {
            return Ok(false);
        };
        let id = self.thread;
        if input.thread != id
            || !input.message.attachments.is_empty()
            || input.permission_mode != PermissionMode::ApprovalRequired
            || !input.model.options.is_empty()
        {
            return Ok(false);
        }
        let owner = self.shared.identity.local_origin();
        let profile = profile.clone();
        let input = input.clone();
        self.shared
            .store
            .run(move |s| {
                s.read(|r| {
                    let state: BotStream = r.load(bot)?;
                    let Some((job, worker)) = state
                        .bot()
                        .filter(|b| b.is_standing(parent))
                        .and_then(|b| b.worker(id))
                    else {
                        return Ok(false);
                    };
                    let Some(first) = worker.first.as_ref() else {
                        return Ok(false);
                    };
                    if job.id() != task
                        || !job.phase().is_open()
                        || job.parent().is_some()
                        || job.handed_from().is_some()
                        || job.peer_command().is_some()
                        || worker.parent != parent
                        || worker.spec.profile != profile
                        || worker.spec.permission_mode != input.permission_mode
                        || worker.spec.tools.iter().next().is_some()
                        || worker.spec.model != input.model
                        || first.turn != input.turn
                        || first.message != input.message
                    {
                        return Ok(false);
                    }
                    let caller: ThreadStream = r.load(parent)?;
                    let Some(decision) = caller
                        .thread()
                        .filter(|t| t.role() == ThreadRole::Standing { bot })
                        .and_then(|t| crate::tools::worker_approval(t, task, id, first))
                    else {
                        return Ok(false);
                    };
                    let item = crate::effects::inbox_id(parent, "task", task.as_uuid());
                    Ok(r.required_origin_of(parent, EventRef::InboxQueued(item))?
                        == Some(owner.clone())
                        && r.required_origin_of(parent, EventRef::DecisionAnswered(decision))?
                            == Some(owner))
                })
            })
            .await
            .map_err(|_| crate::EngineError::Unavailable)?
            .map_err(crate::EngineError::Store)
    }
}
