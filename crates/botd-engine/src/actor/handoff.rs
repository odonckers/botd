//! The effects of a task handed from one bot to another, and of a step the
//! person approved.
//!
//! Each side of a hand-off is a fact on one bot's stream. The standing thread
//! of the bot that owes the effect carries it to the other stream as a fact
//! under the effect's own id, so a crash between the two leaves the effect
//! pending and nothing twice.

use std::time::Duration;

use botd_domain::{
    BotEngineCommand, DecisionId, EngineCommand, Gate, HandedFrom, Hops, InboxSource, TaskId,
    TaskOutcome, TaskPhase,
};
use botd_store::Outcome;

use super::{Actor, Fatal, Handout, Msg};
use crate::effects::{self, Effect};
use crate::{Engine, EngineError, bots, stream};

/// The wait before a step the person approved is tried again, when botd
/// could not try it.
const RELEASE_RETRY: Duration = Duration::from_secs(5);

/// A step to carry out, and the decision that approved it.
pub(super) struct ReleaseJob {
    decision: DecisionId,
    gate: Gate,
}

impl Actor {
    /// Gives the bot a task was handed to it: the bot that receives it
    /// records it as its own. When that bot is gone, or its stream refuses
    /// the task, the hand-off ends here, as failed, and the bot that handed
    /// it over is told how.
    pub(super) async fn handing_off(
        &self,
        effect: &Effect,
        handed: TaskId,
    ) -> Result<Option<Handout>, Fatal> {
        let Some(bot) = self.role().standing_bot() else {
            return Ok(None);
        };
        let mine = self.bot_stream(bot).await?;
        let Some(record) = mine
            .bot()
            .and_then(|b| b.handed().get(&handed))
            .filter(|h| h.is_open())
        else {
            return Ok(None);
        };
        let failed = |why: String| {
            Ok(Some(Handout::BotFact(
                bot,
                BotEngineCommand::EndHandedOff {
                    handed,
                    outcome: format!("failed: {why}"),
                },
            )))
        };
        let spec = &record.spec;
        let receiver = self.bot_stream(spec.to).await?;
        if receiver.bot().is_none_or(botd_domain::Bot::is_removed) {
            return failed("the bot it was handed to no longer exists".to_owned());
        }
        let command = BotEngineCommand::ReceiveTask {
            task: handed,
            handed_from: HandedFrom {
                bot,
                chain: spec.chain.clone(),
            },
            title: spec.title.clone(),
            brief: spec.brief.clone(),
            hops: spec.hops,
        };
        let id = effects::derived("receive", self.id, handed.as_uuid());
        let origin = effect.origin.clone();
        let shared = std::sync::Arc::clone(&self.shared);
        match stream::bot_fact(&self.shared, spec.to, id, origin.clone(), move |s| {
            let dir = shared.bots.directory();
            let to = dir
                .unique(s.id())
                .ok_or(botd_domain::Rejection::NotCreated)?;
            if to.internal()
                && (!dir.authenticated_sender(bot, &shared.identity, &origin)
                    || !dir
                        .unique(bot)
                        .is_some_and(|sender| dir.reach(sender, to).hand_off))
            {
                return Err(botd_domain::Rejection::NotCreated);
            }
            s.decide(&command)
        })
        .await
        {
            Ok(Outcome::Accepted { .. }) => Ok(None),
            Ok(Outcome::Rejected(rejection)) => failed(format!(
                "the bot it was handed to could not take it: {rejection}"
            )),
            Err(EngineError::Unavailable) => Err(Fatal::Storage),
            Err(error) => Err(Fatal::Refused(error.to_string())),
        }
    }

    /// The fact that tells the bot a task was handed from how it ended.
    pub(super) async fn handing_back(&self, task: TaskId) -> Result<Option<Handout>, Fatal> {
        let Some(bot) = self.role().standing_bot() else {
            return Ok(None);
        };
        let mine = self.bot_stream(bot).await?;
        let Some((origin, outcome)) = mine
            .bot()
            .and_then(|b| b.task(task))
            .filter(|t| !t.phase().is_open())
            .and_then(|t| {
                let outcome = match (t.phase(), t.outcome()) {
                    (_, Some(TaskOutcome::Done { summary })) => format!("done: {summary}"),
                    (_, Some(TaskOutcome::Failed { reason })) => format!("failed: {reason}"),
                    (TaskPhase::Cancelled, _) => "cancelled".to_owned(),
                    _ => "ended".to_owned(),
                };
                Some((t.handed_from()?.bot, outcome))
            })
        else {
            return Ok(None);
        };
        let outcome = if self.shared.bots.directory().admits(bot, origin) {
            outcome
        } else {
            "outcome withheld".into()
        };
        Ok(Some(Handout::BotFact(
            origin,
            BotEngineCommand::EndHandedOff {
                handed: task,
                outcome,
            },
        )))
    }

    /// The command that tells this thread how a task its bot handed over
    /// ended.
    pub(super) async fn handed_report(
        &self,
        effect: &Effect,
        handed: TaskId,
    ) -> Result<Option<EngineCommand>, Fatal> {
        let Some(bot) = self.own_bot().await? else {
            return Ok(None);
        };
        let Some(record) = bot.handed().get(&handed) else {
            return Ok(None);
        };
        let Some(outcome) = &record.ended else {
            return Ok(None);
        };
        let to = bots::named_bot(&self.shared.bots.directory(), record.spec.to);
        Ok(Some(EngineCommand::QueueInbox {
            item: effects::inbox_id(self.id, "handed", effect.id.as_uuid()),
            source: InboxSource::HandedOff { handed },
            text: format!(
                "The task you handed to {to} ({}) ended, {outcome}",
                record.spec.title
            ),
            hops: record.spec.hops,
        }))
    }

    /// The step the person approved, read from the decision.
    pub(super) fn releasing(&self, decision: DecisionId) -> Option<ReleaseJob> {
        let found = self.state.thread()?.decision(decision)?;
        found.approved().then_some(())?;
        Some(ReleaseJob {
            decision,
            gate: found.gate()?.clone(),
        })
    }

    /// Does the step on a task of its own, so a slow step holds up neither
    /// the actor nor the runner, and says what came of it. A step botd could
    /// not try is tried again after a pause.
    pub(super) fn release(&mut self, effect: Effect, job: ReleaseJob) {
        self.settling.retain(|task| !task.is_finished());
        let engine = Engine {
            shared: std::sync::Arc::clone(&self.shared),
        };
        let (thread, me) = (self.id, self.me.clone());
        let task = tokio::spawn(async move {
            let ReleaseJob { decision, gate } = job;
            let said = engine
                .release(thread, decision, gate, &effect.origin)
                .await
                .ok();
            if said.is_none() {
                tokio::time::sleep(RELEASE_RETRY).await;
            }
            let _ = me.send(Msg::Released { effect, said });
        });
        self.settling.push(task.abort_handle());
    }

    /// Takes in what came of an approved step: the thread reads it as the
    /// answer to its decision. Nothing came of it when botd could not try,
    /// and the effect waits.
    pub(super) async fn released(
        &mut self,
        effect: Effect,
        said: Option<String>,
    ) -> Result<(), Fatal> {
        self.running.remove(&effect.id);
        let (Subject::Decision(decision), Some(said)) = (effect.subject, said) else {
            self.todo.push_back(effect);
            return Ok(());
        };
        let command = EngineCommand::QueueInbox {
            item: decision.answer_item(),
            source: InboxSource::Answer { decision },
            text: format!("The person approved your step (decision {decision}). {said}"),
            hops: Hops::ZERO,
        };
        self.record_done(&effect, &[command]).await
    }
}

use crate::effects::Subject;
