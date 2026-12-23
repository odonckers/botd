//! Attribute a terminal command item only to its original decision.
use super::{Decision, Result, Reviews, invalid};
use botd_harness::{
    HarnessEvent,
    domain::{
        ClosedStatus, HarnessContent, ItemOutcome, ItemResult, ThreadId, TurnId, TurnOutcome,
    },
    ids,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Completion {
    id: String,
    command: String,
    cwd: String,
    status: String,
    aggregated_output: Option<String>,
    exit_code: Option<i32>,
}

impl Reviews {
    pub(in crate::protocol::driver) fn end(
        &mut self,
        thread: ThreadId,
        outcome: &TurnOutcome,
    ) -> Result<()> {
        if self.cancelling.remove(&thread).is_some() && !matches!(outcome, TurnOutcome::Interrupted)
        {
            return Err(invalid());
        }
        // A successful turn must account for each approved command.
        if let Some((_, Decision::Accept)) = self.answered.remove(&thread)
            && matches!(outcome, TurnOutcome::Completed)
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(in crate::protocol::driver) fn result(
        &mut self,
        thread: ThreadId,
        turn: TurnId,
        item: &Value,
    ) -> Result<Option<HarnessEvent>> {
        let cancelled = self.cancelling.get_mut(&thread);
        let interrupted = cancelled.is_some();
        let (review, decision) = if let Some(pending) = cancelled {
            (pending.take().ok_or_else(invalid)?, Decision::Decline)
        } else {
            self.answered.remove(&thread).ok_or_else(invalid)?
        };
        let expected = &review.prompt.params;
        let actual: Completion = serde_json::from_value(item.clone()).map_err(|_| invalid())?;
        if turn != review.turn
            || expected.item_id != actual.id
            || expected.command != actual.command
            || expected.cwd.as_ref() != Some(&actual.cwd)
        {
            return Err(invalid());
        }
        let (status, result) = match (decision, actual.status.as_str()) {
            (Decision::Decline, "declined")
                if actual.exit_code.is_none() && actual.aggregated_output.is_none() =>
            {
                if interrupted {
                    return Ok(None);
                }
                (ClosedStatus::Failed, None)
            }
            (Decision::Accept, "completed" | "failed") => {
                let success = actual.status == "completed" && actual.exit_code == Some(0);
                (
                    if success {
                        ClosedStatus::Completed
                    } else {
                        ClosedStatus::Failed
                    },
                    Some(ItemResult::Command {
                        output: actual.aggregated_output.unwrap_or_default(),
                        exit_code: actual.exit_code,
                    }),
                )
            }
            _ => return Err(invalid()),
        };
        Ok(Some(HarnessEvent::Item {
            thread,
            turn,
            item: ids::item(thread, turn, &actual.id),
            content: HarnessContent::Command {
                command: actual.command,
            },
            outcome: Some(ItemOutcome { status, result }),
        }))
    }
}
