//! How an effect is carried out, read from the thread's state.

use std::collections::BTreeMap;
use std::sync::Arc;

use botd_domain::{
    BotEngineCommand, BotId, EngineCommand, Feature, ItemContent, ProviderInstanceId,
    RequestResolution, ThreadId, ThreadStream, TurnId, TurnPhase,
};
use botd_provider::{ProviderDriver, TurnInput};

use super::handoff::ReleaseJob;
use crate::bots::RememberJob;
use crate::effects::{Effect, Kind, Subject};
use crate::runner::{Interrupt, Job};

/// How an effect is carried out.
pub(super) enum Handout {
    /// By the runner, in order.
    Job(Job),
    /// By the runner, cutting through what it is doing.
    Interrupt(Interrupt),
    /// By a checkpoint task of its own.
    Settle(TurnId),
    /// By a memory call on a task of its own.
    Remember(RememberJob),
    /// By the step the person approved, on a task of its own.
    Release(ReleaseJob),
    /// By recording facts on the thread's own stream, at once, as one batch.
    Facts(Vec<EngineCommand>),
    /// By recording a fact on the bot's stream, at once, under the effect's
    /// own id.
    BotFact(BotId, BotEngineCommand),
    /// By another try after a pause: it could not be done now.
    Defer,
}

impl Handout {
    /// By recording one fact on the thread's own stream.
    pub(super) fn fact(command: EngineCommand) -> Self {
        Self::Facts(vec![command])
    }
}

/// What carrying out `effect` takes, from the thread's state. `None` when
/// the effect no longer applies, as after recovery settled its turn.
pub(super) fn handout(
    id: ThreadId,
    state: &ThreadStream,
    drivers: &BTreeMap<ProviderInstanceId, Arc<dyn ProviderDriver>>,
    effect: Effect,
) -> Option<Handout> {
    let thread = state.thread()?;
    match (effect.kind, effect.subject) {
        (Kind::StartTurn, Subject::Turn(turn)) => {
            let t = thread
                .turn(turn)
                .filter(|t| t.phase() == TurnPhase::Starting)?;
            let settings = t.settings()?.clone();
            // Only the instance that issued a reference can resume it, and
            // only if it says it can resume at all.
            let native = drivers
                .get(&settings.provider)
                .filter(|d| d.capabilities().has(Feature::Resume))
                .and_then(|_| thread.resumable_by(&settings.provider))
                .cloned();
            let ItemContent::UserMessage(message) = thread.item(t.prompt())?.content().clone()
            else {
                return None;
            };
            Some(Handout::Job(Job::StartTurn {
                effect,
                provider: settings.provider,
                role: thread.role(),
                input: TurnInput {
                    thread: id,
                    turn,
                    message,
                    model: settings.model,
                    permission_mode: settings.permission_mode,
                },
                native,
            }))
        }
        (Kind::Interrupt, Subject::Turn(turn)) => thread
            .turn(turn)
            .filter(|t| t.phase().is_in_flight())
            .map(|_| Handout::Interrupt(Interrupt { effect, turn })),
        (Kind::Answer, Subject::Request(request)) => {
            let r = thread.request(request)?;
            let RequestResolution::Answered { answer } = r.resolution()? else {
                return None;
            };
            // Only a turn that still runs waits on the answer.
            thread
                .turn(r.turn())
                .filter(|t| matches!(t.phase(), TurnPhase::Running | TurnPhase::WaitingOnUser))?;
            Some(Handout::Job(Job::Answer {
                effect,
                turn: r.turn(),
                request,
                answer: answer.clone(),
            }))
        }
        (Kind::Settle, Subject::Turn(turn)) => thread
            .turn(turn)
            .filter(|t| t.phase() == TurnPhase::Finishing)
            .map(|_| Handout::Settle(turn)),
        _ => None,
    }
}
