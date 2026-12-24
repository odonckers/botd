//! One reply per local owner task. The inbox and response are durable so a
//! restart between turn settlement and task reporting needs no new inference.
use botd_domain::{
    BotEngineCommand, EngineCommand, HarnessContent, InboxSource, ItemContent, Task, TaskReport,
    TextField, Thread, ThreadEvent, TurnId, TurnOutcome,
};
use botd_store::EventRef;

use super::{Actor, Fatal, Handout, Kind, Subject};
use crate::bots;
use crate::effects::{Acting, Effect};

impl Actor {
    fn answers_tasks(&self) -> bool {
        self.state
            .thread()
            .and_then(|thread| self.shared.drivers.get(thread.profile()))
            .is_some_and(|d| d.requires_direct_owner() && d.answers_owner_tasks())
    }

    pub(super) fn task_delivery(&self, task: &Task) -> EngineCommand {
        let mut command = bots::task_item(self.id, task, &self.shared.bots.directory());
        if self.answers_tasks()
            && let EngineCommand::QueueInbox { text, .. } = &mut command
        {
            *text = format!(
                "Answer this text task in one reply. No tools, workers or project access. Begin your final answer with DONE: followed by the result or FAILED: followed by the reason.\n\n{}\n\n{}",
                task.title(),
                task.brief()
            );
        }
        command
    }

    pub(super) fn owe_owner_results(
        &self,
        events: &[ThreadEvent],
        acting: &Acting<'_>,
        owed: &mut Vec<Effect>,
    ) {
        if !self.answers_tasks() || self.role().standing_bot().is_none() {
            return;
        }
        for event in events {
            if let ThreadEvent::TurnSettled { turn, .. } = event
                && let Some(InboxSource::Task { .. }) =
                    self.state.thread().and_then(|t| t.carried_source(*turn))
            {
                owed.push(acting.effect(self.id, Kind::OwnerTaskResult, Subject::Turn(*turn)));
            }
        }
    }

    pub(super) async fn owner_task_result(&self, turn: TurnId) -> Result<Option<Handout>, Fatal> {
        let Some(thread) = self.state.thread() else {
            return Ok(None);
        };
        let (Some(bot), Some(InboxSource::Task { task }), Some(item)) = (
            thread.role().standing_bot(),
            thread.carried_source(turn),
            thread.turn(turn).and_then(botd_domain::Turn::carries),
        ) else {
            return Ok(None);
        };
        // A replay can outlive the process and the profile. Check the
        // original sender again before writing to the task's stream.
        let source = self
            .shared
            .origin_of(self.id, EventRef::InboxQueued(item))
            .await?;
        if source != Some(self.shared.identity.local_origin()) {
            return Ok(None);
        }
        let state = self.bot_stream(bot).await?;
        let Some(record) = state.bot().and_then(|b| b.local_task(task)) else {
            return Ok(None);
        };
        if !record.phase().is_open() || record.handed_from().is_some() || record.parent().is_some()
        {
            return Ok(None);
        }
        let report = if record.after().next().is_some() {
            failed("owner text tasks cannot have prerequisites")
        } else {
            outcome(thread, turn)
        };
        Ok(Some(Handout::BotFact(
            bot,
            BotEngineCommand::ReportTask { task, report },
        )))
    }
}

fn failed(reason: &str) -> TaskReport {
    TaskReport::Failed {
        reason: reason.to_owned(),
    }
}

fn outcome(thread: &Thread, turn: TurnId) -> TaskReport {
    match thread.turn(turn).and_then(botd_domain::Turn::outcome) {
        Some(TurnOutcome::Completed) => {}
        Some(TurnOutcome::Interrupted) => return failed("owner task interrupted"),
        _ => return failed("owner task failed before completion"),
    }
    let reply = thread
        .items()
        .iter()
        .rev()
        .filter(|item| item.turn() == turn)
        .find_map(|item| match item.content() {
            ItemContent::Harness(HarnessContent::AssistantMessage { text }) => Some(text.as_str()),
            _ => None,
        });
    parse_report(reply.unwrap_or_default())
}

fn parse_report(text: &str) -> TaskReport {
    let invalid = || failed("no valid task result in the final reply");
    let Some((status, body)) = text.trim().split_once(':') else {
        return invalid();
    };
    let body = body.trim();
    if TextField::Summary.require(body).is_err()
        || TextField::Summary.no_control_in_prose(body).is_err()
    {
        return invalid();
    }
    match status {
        "DONE" => TaskReport::Done {
            summary: body.to_owned(),
        },
        "FAILED" => failed(body),
        _ => invalid(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_reply_must_explicitly_report_an_outcome() {
        assert_eq!(
            parse_report("DONE: result\nnext line"),
            TaskReport::Done {
                summary: "result\nnext line".into()
            }
        );
        assert_eq!(
            parse_report("FAILED: cannot answer"),
            failed("cannot answer")
        );
        for invalid in [
            "",
            "DONE:",
            "DONE:   ",
            "maybe DONE: text",
            "DONE: \x1b[2Jclear",
            "done: yes",
        ] {
            assert!(matches!(parse_report(invalid), TaskReport::Failed { .. }));
        }
        let long = "x".repeat(TextField::Summary.limit() + 1);
        assert!(matches!(
            parse_report(&format!("DONE: {long}")),
            TaskReport::Failed { .. }
        ));
    }
}
