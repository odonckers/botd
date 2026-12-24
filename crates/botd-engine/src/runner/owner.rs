//! Direct owner profiles never inherit permission from another turn or bot.
use super::{Interrupt, ProfileId, Runner, Step, ThreadRole, TurnId};
use botd_domain::{Identity, Origin};
use botd_harness::Skill;
use botd_store::EventRef;
use tokio::sync::mpsc;

fn permits(identity: &Identity, role: ThreadRole, source: Option<&Origin>) -> bool {
    matches!(role, ThreadRole::Session | ThreadRole::Standing { .. })
        && source == Some(&identity.local_origin())
}

impl Runner {
    pub(super) async fn admit(
        &self,
        profile: &ProfileId,
        role: ThreadRole,
        turn: TurnId,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
    ) -> Step<()> {
        if !self
            .shared
            .drivers
            .get(profile)
            .is_some_and(|driver| driver.requires_direct_owner())
        {
            return Step::Done(Ok(()));
        }
        // The start effect names the daemon. Only the original queue event
        // distinguishes a local device from a relay, a worker or the inbox.
        let origin = self
            .shared
            .origin_of(self.thread, EventRef::TurnQueued(turn));
        tokio::select! {
            biased;
            interrupt = interrupts.recv() => Step::Cut(interrupt),
            source = tokio::time::timeout(self.shared.timeouts.call, origin) => Step::Done(match source {
                Ok(Ok(source)) if permits(&self.shared.identity, role, source.as_ref()) => Ok(()),
                Ok(Ok(_)) => Err("this profile requires a direct message from the local owner".into()),
                _ => Err("could not verify the owner of this turn".into()),
            })
        }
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
