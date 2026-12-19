//! What a bot's standing thread reads when a task others come after ends.

use botd_domain::{EngineCommand, Hops, InboxSource, OrderKind, TaskId, TaskOutcome, TaskPhase};

use super::{Actor, Fatal};
use crate::effects::{self, Effect};

impl Actor {
    /// The command that tells this thread what the end of `ended` means for
    /// the open tasks that come after it: which may start now, which no
    /// longer wait to finish, and which wait on a task that will never be
    /// done. `None` when the end changes nothing the bot must hear.
    pub(super) async fn order_report(
        &self,
        effect: &Effect,
        ended: TaskId,
    ) -> Result<Option<EngineCommand>, Fatal> {
        let Some(bot) = self.own_bot().await? else {
            return Ok(None);
        };
        let Some(gone) = bot.task(ended).filter(|t| !t.phase().is_open()) else {
            return Ok(None);
        };
        let named = |task: &botd_domain::Task| format!("task {} ({})", task.id(), task.title());
        let mut lines = Vec::new();
        for id in bot.before(ended) {
            let Some(task) = bot.task(id).filter(|t| t.phase().is_open()) else {
                continue;
            };
            let Some(link) = task.after().find(|l| l.task == ended) else {
                continue;
            };
            let waiting = bot.waiting_on(id);
            let said = match gone.phase() {
                TaskPhase::Done => {
                    let starts = waiting.iter().all(|l| l.kind != OrderKind::StartAfter);
                    match link.kind {
                        OrderKind::StartAfter if starts => Some("can start now"),
                        OrderKind::FinishAfter if waiting.is_empty() => {
                            Some("no longer waits to finish")
                        }
                        _ => None,
                    }
                    .map(|what| {
                        format!("{} {what}: {} is done.", capital(&named(task)), named(gone))
                    })
                }
                TaskPhase::Failed => Some(format!(
                    "{} waits on {}, which failed: {}",
                    capital(&named(task)),
                    named(gone),
                    match gone.outcome() {
                        Some(TaskOutcome::Failed { reason }) => reason.as_str(),
                        _ => "no reason given",
                    }
                )),
                TaskPhase::Cancelled => Some(format!(
                    "{} waits on {}, which was cancelled.",
                    capital(&named(task)),
                    named(gone)
                )),
                TaskPhase::Queued | TaskPhase::Working => None,
            };
            lines.extend(said);
        }
        if lines.is_empty() {
            return Ok(None);
        }
        Ok(Some(EngineCommand::QueueInbox {
            item: effects::inbox_id(self.id, "order", effect.id.as_uuid()),
            source: InboxSource::TaskOrder { task: ended },
            text: lines.join("\n"),
            hops: Hops::ZERO,
        }))
    }
}

/// `text` with its first letter in capitals.
fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}
