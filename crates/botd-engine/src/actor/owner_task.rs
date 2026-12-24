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

    fn coordinates(&self) -> bool {
        self.state
            .thread()
            .and_then(|t| self.shared.drivers.get(t.profile()))
            .is_some_and(|d| {
                d.requires_direct_owner() && d.answers_owner_tasks() && d.coordinates_owner_tasks()
            })
    }

    pub(super) fn local_receipt(&self, source: InboxSource) -> bool {
        matches!(source, InboxSource::Answer {decision} if self.coordinates()
            && self.state.thread().and_then(|t| t.decision(decision)).is_some_and(crate::tools::owner_gate))
    }

    /// Process the actual decision and durable assignment, never the
    /// human-readable text that describes the result of a release.
    pub(super) async fn worker_receipt(
        &self,
        decision: botd_domain::DecisionId,
    ) -> Result<Option<Handout>, Fatal> {
        let Some(thread) = self.state.thread() else {
            return Ok(None);
        };
        let Some(d) = thread
            .decision(decision)
            .filter(|d| crate::tools::owner_gate(d))
        else {
            return Ok(None);
        };
        let (Some(bot), Some(task)) = (thread.role().standing_bot(), d.task()) else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        let Some(job) = state
            .bot()
            .filter(|b| b.is_standing(self.id))
            .and_then(|b| b.local_task(task))
        else {
            return Ok(None);
        };
        if !job.phase().is_open()
            || job.workers().iter().any(|w| {
                w.parent == self.id
                    && w.first.as_ref().is_some_and(|first| {
                        crate::tools::worker_approval(thread, task, w.thread, first)
                            == Some(decision)
                    })
            })
        {
            return Ok(None);
        }
        let reason = if d.approved() {
            "approved worker could not start"
        } else {
            "worker request denied"
        };
        Ok(Some(Handout::BotFact(
            bot,
            BotEngineCommand::ReportTask {
                task,
                report: failed(reason),
            },
        )))
    }

    pub(super) fn task_delivery(&self, task: &Task) -> EngineCommand {
        let mut command = bots::task_item(self.id, task, &self.shared.bots.directory());
        if self.answers_tasks()
            && let EngineCommand::QueueInbox { text, .. } = &mut command
        {
            if self.coordinates() {
                *text = format!(
                    "Answer this text task with DONE: followed by the result or FAILED: followed by the reason. No project access. If the owner asks for a named worker preset, you may instead propose one text assignment for approval. Return only WORKER: {{\"preset\":\"name\",\"prompt\":\"assignment\"}} on one line.\n\n{}\n\n{}",
                    task.title(),
                    task.brief()
                );
                return command;
            }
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
            let subject = match event {
                ThreadEvent::TurnSettled { turn, .. } => {
                    match self.state.thread().and_then(|t| t.carried_source(*turn)) {
                        Some(InboxSource::Task { .. }) => Subject::Turn(*turn),
                        Some(InboxSource::WorkerResult { .. }) if self.coordinates() => {
                            Subject::Turn(*turn)
                        }
                        _ => continue,
                    }
                }
                ThreadEvent::InboxQueued {
                    source: source @ InboxSource::Answer { decision },
                    ..
                } if self.local_receipt(*source) => Subject::Decision(*decision),
                _ => continue,
            };
            owed.push(acting.effect(self.id, Kind::OwnerTaskResult, subject));
        }
    }

    pub(super) async fn owner_task_result(&self, turn: TurnId) -> Result<Option<Handout>, Fatal> {
        let Some(thread) = self.state.thread() else {
            return Ok(None);
        };
        let Some(bot) = thread.role().standing_bot() else {
            return Ok(None);
        };
        let (task, original) = match thread.carried_source(turn) {
            Some(InboxSource::Task { task }) => (task, true),
            Some(InboxSource::WorkerResult { task, .. }) => (task, false),
            _ => return Ok(None),
        };
        let item = crate::effects::inbox_id(self.id, "task", task.as_uuid());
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
        if original
            && self.coordinates()
            && thread.turn(turn).and_then(botd_domain::Turn::outcome)
                == Some(&TurnOutcome::Completed)
            && reply(thread, turn)
                .and_then(crate::tools::Proposal::parse)
                .is_some_and(|proposal| proposal.held(thread, turn, task))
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
    parse_report(reply(thread, turn).unwrap_or_default())
}

fn reply(thread: &Thread, turn: TurnId) -> Option<&str> {
    thread
        .items()
        .iter()
        .rev()
        .filter(|item| item.turn() == turn)
        .find_map(|item| match item.content() {
            ItemContent::Harness(HarnessContent::AssistantMessage { text }) => Some(text.as_str()),
            _ => None,
        })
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
