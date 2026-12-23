//! A single outstanding read on the sealed sample profile. No grant survives
//! a turn, and the caller can choose only the options shown in the event.
use super::{Profile, Result, State, invalid};
use crate::transport::{Decision, Incoming, Prompt};
use botd_harness::{
    HarnessEvent, ThreadDisposition,
    domain::{
        ApprovalAction, RequestAnswer, RequestDetails, RequestId, RequestOption, ThreadId, TurnId,
        TurnOutcome,
    },
    ids,
};
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

pub(super) struct Pending {
    thread: ThreadId,
    turn: TurnId,
    request: RequestId,
    prompt: Prompt,
    expires: Instant,
}

impl Pending {
    pub(super) fn withdrawn(&self) -> HarnessEvent {
        HarnessEvent::RequestWithdrawn {
            thread: self.thread,
            turn: self.turn,
            request: self.request,
        }
    }

    fn opened(&self) -> HarnessEvent {
        HarnessEvent::RequestOpened {
            thread: self.thread,
            turn: self.turn,
            request: self.request,
            details: RequestDetails::Approval {
                action: ApprovalAction::FileRead,
                summary: "Read the synthetic file sample".into(),
                options: [
                    ("accept", "Read once"),
                    ("decline", "Deny"),
                    ("cancel", "Cancel turn"),
                ]
                .into_iter()
                .map(|(id, label)| RequestOption {
                    id: id.into(),
                    label: label.into(),
                    description: None,
                })
                .collect(),
            },
        }
    }
}

impl Profile {
    pub(super) async fn read_next(&mut self) -> Result<()> {
        let Some(sample) = self.restriction.sample.as_ref() else {
            return Err(invalid());
        };
        if let Some(pending) = &self.pending {
            if pending.expires <= Instant::now() {
                return Err(invalid());
            }
            let raw = timeout_at(pending.expires, self.transport.receive_pending())
                .await
                .map_err(|_| invalid())??;
            return self
                .routes
                .notify(&serde_json::from_str(&raw).map_err(|_| invalid())?);
        }
        let Some((native, route)) = self
            .routes
            .threads
            .iter()
            .find(|(_, r)| r.running.is_some())
        else {
            return Err(invalid());
        };
        let State::Active { turn: actual, .. } = &route.connection.state else {
            return Err(invalid());
        };
        let thread = route.id;
        let turn = route.running.ok_or_else(invalid)?;
        match self.transport.receive_fixture(native, actual).await? {
            Incoming::Frame(raw) => {
                let frame: Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
                self.routes.notify(&frame)?;
            }
            Incoming::Approval(prompt) => {
                if self.routes.expected_read.is_some() {
                    return Err(invalid());
                }
                let request =
                    ids::request(thread, turn, &format!("{}:{}", actual, prompt.call_id()));
                let pending = Pending {
                    thread,
                    turn,
                    request,
                    prompt,
                    expires: Instant::now() + sample.limit,
                };
                self.routes.events.push_back(pending.opened());
                self.pending = Some(pending);
            }
        }
        Ok(())
    }

    pub(super) async fn answer(
        &mut self,
        thread: ThreadId,
        id: RequestId,
        answer: RequestAnswer,
    ) -> Result<()> {
        if self.restriction.command_limit.is_some() {
            return self.answer_command(thread, id, answer).await;
        }
        let pending = self.pending.as_ref().ok_or_else(invalid)?;
        if pending.thread != thread || pending.request != id || pending.expires <= Instant::now() {
            return Err(invalid());
        }
        let RequestAnswer::Choose { option } = answer else {
            return Err(invalid());
        };
        let decision = match option.as_str() {
            "accept" => Decision::Accept,
            "decline" => Decision::Decline,
            "cancel" => return self.cancel_read(thread, pending.turn).await,
            _ => return Err(invalid()),
        };
        let sample = self.restriction.sample.as_ref().ok_or_else(invalid)?;
        let pending = self.pending.take().ok_or_else(invalid)?;
        let withdrawn = pending.withdrawn();
        let call_id = pending.prompt.call_id().to_owned();
        let mut output = "denied".to_owned();
        let mut success = false;
        let result = self
            .transport
            .answer_fixture(pending.prompt, decision, |path| {
                "read failed".clone_into(&mut output);
                let text = (sample.read)(path)?;
                output.clone_from(&text);
                success = true;
                Ok(text)
            })
            .await;
        if result.is_err() {
            self.routes.events.push_back(withdrawn);
            self.retire().await;
        } else {
            self.routes.expected_read = Some((call_id, success, output));
        }
        result
    }

    pub(super) async fn cancel_read(&mut self, thread: ThreadId, turn: TurnId) -> Result<()> {
        if self
            .pending
            .as_ref()
            .is_none_or(|p| p.thread != thread || p.turn != turn)
        {
            return Err(invalid());
        }
        let p = self.pending.take().ok_or_else(invalid)?;
        self.routes.events.push_back(p.withdrawn());
        self.transport.shutdown().await;
        self.routes.threads.clear();
        self.routes.events.push_back(HarnessEvent::TurnEnded {
            thread,
            turn,
            outcome: TurnOutcome::Interrupted,
            disposition: ThreadDisposition::Broken,
            prompt_dropped: false,
        });
        Ok(())
    }
}
