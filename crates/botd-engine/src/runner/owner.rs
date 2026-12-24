//! Direct owner profiles never inherit permission from another turn or bot.
use super::{Interrupt, ProfileId, Runner, Step, ThreadRole, TurnId};
use botd_domain::{Identity, Origin};
use botd_harness::Skill;
use botd_store::EventRef;
use tokio::sync::mpsc;

mod coordinator;
mod worker;

pub(super) use coordinator::Coordinator;

fn permits(identity: &Identity, role: ThreadRole, source: Option<&Origin>) -> bool {
    matches!(role, ThreadRole::Session | ThreadRole::Standing { .. })
        && source == Some(&identity.local_origin())
}

impl Runner {
    pub(super) async fn admit(
        &self,
        profile: &ProfileId,
        role: ThreadRole,
        input: &mut botd_harness::TurnInput,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
    ) -> Step<()> {
        let Some(driver) = self
            .shared
            .drivers
            .get(profile)
            .filter(|d| d.requires_direct_owner() || d.requires_owner_worker_approval())
        else {
            return Step::Done(Ok(()));
        };
        let worker = driver.requires_owner_worker_approval();
        let check = async {
            if worker {
                Ok(driver.requires_direct_owner()
                    && self.check_worker(profile, role, input).await?)
            } else if self
                .check_sender(role, input.turn, driver.answers_owner_tasks())
                .await?
            {
                Ok(true)
            } else if driver.requires_direct_owner()
                && driver.answers_owner_tasks()
                && driver.coordinates_owner_tasks()
            {
                self.check_result(role, input).await
            } else {
                Ok(false)
            }
        };
        tokio::select! {
            biased;
            interrupt = interrupts.recv() => Step::Cut(interrupt),
            source = tokio::time::timeout(self.shared.timeouts.call, check) => Step::Done(match source {
                Ok(Ok(true)) => Ok(()),
                Ok(Ok(false)) if worker => Err("this profile requires the local owner’s approval of one worker assignment".into()),
                Ok(Ok(false)) => Err("this profile requires a direct message from the local owner".into()),
                _ => Err("could not verify the owner of this turn".into()),
            })
        }
    }

    async fn check_sender(
        &self,
        role: ThreadRole,
        turn: TurnId,
        answers_tasks: bool,
    ) -> Result<bool, crate::EngineError> {
        let source = self
            .shared
            .origin_of(self.thread, EventRef::TurnQueued(turn))
            .await?;
        if permits(&self.shared.identity, role, source.as_ref()) {
            return Ok(true);
        }
        let ThreadRole::Standing { bot } = role else {
            return Ok(false);
        };
        let owner = self.shared.identity.local_origin();
        if !answers_tasks || source != Some(self.shared.identity.daemon_origin(&owner.chain())) {
            return Ok(false);
        }
        // The daemon creates a delivery turn. Its chain alone cannot
        // distinguish the local socket from another device or legacy work.
        // Read the immutable inbox sender and the current task together.
        let id = self.thread;
        self.shared
            .store
            .run(move |s| {
                s.read(|r| {
                    let state: botd_domain::ThreadStream = r.load(id)?;
                    let Some(thread) = state.thread().filter(|t| t.role() == role) else {
                        return Ok(false);
                    };
                    let (Some(botd_domain::InboxSource::Task { task }), Some(item)) = (
                        thread.carried_source(turn),
                        thread.turn(turn).and_then(botd_domain::Turn::carries),
                    ) else {
                        return Ok(false);
                    };
                    if item != crate::effects::inbox_id(id, "task", task.as_uuid())
                        || r.required_origin_of(id, EventRef::InboxQueued(item))? != Some(owner)
                    {
                        return Ok(false);
                    }
                    let state: botd_domain::BotStream = r.load(bot)?;
                    Ok(state
                        .bot()
                        .filter(|b| b.is_standing(id))
                        .and_then(|b| b.local_task(task))
                        .is_some_and(|t| {
                            t.phase() == botd_domain::TaskPhase::Queued
                                && t.handed_from().is_none()
                                && t.peer_command().is_none()
                                && t.parent().is_none()
                                && t.after().next().is_none()
                        }))
                })
            })
            .await
            .map_err(|_| crate::EngineError::Unavailable)?
            .map_err(crate::EngineError::Store)
    }
}

pub(super) fn worker_skill() -> Skill {
    Skill {
        name: "botd".into(),
        description: "One approved text assignment.".into(),
        body: "Return one text reply to the requesting bot. No tools or project access are available. Do not claim to have taken actions.".into(),
    }
}

pub(super) fn chat_skill(bot: &crate::bots::BotDecl) -> Skill {
    Skill {
        name: "botd".into(),
        description: "Direct owner conversation.".into(),
        body: format!(
            "You are the bot {}. Reply directly to your owner. No tools are available. Do not claim to have taken actions.",
            bot.name
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use botd_domain::{BotId, DaemonName, DeviceName, TaskId, ThreadId};
    #[test]
    fn direct_owner_rejects_delegates_workers_legacy_and_other_devices() {
        let identity = Identity::new(DaemonName::tidied("primary"), "owner");
        let bot = BotId::from_u128(1);
        let role = ThreadRole::Standing { bot };
        let owner = identity.local_origin();
        assert!(permits(&identity, role, Some(&owner)));
        assert!(permits(&identity, ThreadRole::Session, Some(&owner)));
        assert!(!permits(&identity, ThreadRole::Unknown, Some(&owner)));
        assert!(!permits(
            &identity,
            ThreadRole::Worker {
                bot,
                task: TaskId::from_u128(2),
                parent: ThreadId::from_u128(3)
            },
            Some(&owner)
        ));
        let actor = identity.bot(&"chief".parse().unwrap()).unwrap();
        let other = Identity::new(DaemonName::tidied("secondary"), "owner");
        for source in [
            None,
            Some(identity.device_origin(DeviceName::new("laptop").unwrap())),
            Some(identity.daemon_origin(&owner.chain())),
            Some(identity.daemon_origin(&other.local_origin().chain())),
            Some(identity.tool_origin(actor.clone(), &owner.chain())),
            Some(identity.reply_origin(actor, &owner.chain())),
            Some(identity.session_origin(&owner.chain())),
            Some(other.local_origin()),
        ] {
            assert!(!permits(&identity, role, source.as_ref()));
            assert!(!permits(&identity, ThreadRole::Session, source.as_ref()));
        }
    }
}
