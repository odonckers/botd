//! A command review belongs to the native connection and its active turn.
//! There is no profile-wide grant and a sandbox retry gets a new request.
use super::{Profile, Result, Routes, State, identity, invalid};
use crate::protocol::{Decision, Prompt, RpcId};
use botd_harness::{
    HarnessEvent,
    domain::{
        ApprovalAction, RequestAnswer, RequestDetails, RequestId, RequestOption, ThreadId, TurnId,
    },
    ids,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt::Write as _,
    sync::Arc,
    time::Duration,
};
use tokio::time::{Instant, timeout_at};

mod result;

struct Review {
    thread: ThreadId,
    turn: TurnId,
    request: RequestId,
    prompt: Arc<Prompt>,
    until: Instant,
}

impl Review {
    fn withdrawn(&self) -> HarnessEvent {
        HarnessEvent::RequestWithdrawn {
            thread: self.thread,
            turn: self.turn,
            request: self.request,
        }
    }

    fn opened(&self) -> HarnessEvent {
        let params = &self.prompt.params;
        // Quote each field independently, including any invisible formatting.
        let mut summary = format!("Command {:?}", params.command);
        if let Some(cwd) = &params.cwd {
            let _ = write!(summary, " in {cwd:?}");
        }
        if let Some(reason) = &params.reason {
            let _ = write!(summary, " ({reason:?})");
        }
        HarnessEvent::RequestOpened {
            thread: self.thread,
            turn: self.turn,
            request: self.request,
            details: RequestDetails::Approval {
                action: ApprovalAction::Command,
                summary,
                options: [
                    ("accept", "Allow once"),
                    ("decline", "Deny"),
                    ("cancel", "Cancel turn"),
                ]
                .into_iter()
                .filter(|(id, _)| params.offers(id))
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

#[derive(Default)]
pub(super) struct Reviews {
    pending: HashMap<ThreadId, Review>,
    answered: HashMap<ThreadId, (Review, Decision)>,
    // An interrupt may produce a single declined item before the turn ends.
    cancelling: HashMap<ThreadId, Option<Review>>,
    // The JSON-RPC response carries only the id, even across threads.
    seen: HashSet<RpcId>,
}

impl Reviews {
    pub(super) fn interrupt(&mut self, thread: ThreadId, events: &mut VecDeque<HarnessEvent>) {
        if let Some(review) = self.pending.remove(&thread) {
            events.push_back(review.withdrawn());
            self.cancelling.insert(thread, Some(review));
        }
    }

    pub(super) fn withdraw_all(&mut self, events: &mut VecDeque<HarnessEvent>) {
        self.answered.clear();
        self.cancelling.clear();
        events.extend(self.pending.drain().map(|(_, r)| r.withdrawn()));
    }

    pub(super) fn awaiting(&self, thread: ThreadId, request: RequestId) -> bool {
        self.pending
            .get(&thread)
            .is_some_and(|r| r.request == request)
    }

    fn deadline(&self) -> Option<Instant> {
        self.pending.values().map(|r| r.until).min()
    }
}

impl Routes {
    fn command(&mut self, raw: &str, msg: &Value, limit: Duration) -> Result<()> {
        // Do not truncate a command for review or let one prompt use the
        // entire transport frame budget. Require an explicit working directory.
        if raw.len() > 8192 || !identity(&msg["params"]["cwd"])?.starts_with('/') {
            return Err(invalid());
        }
        let native = identity(&msg["params"]["threadId"])?;
        let route = self.threads.get_mut(native).ok_or_else(invalid)?;
        let thread = route.id;
        let turn = route.running.ok_or_else(invalid)?;
        let prompt = route.connection.receive(raw).ok_or_else(invalid)?;
        if let Some((previous, decision)) = self.commands.answered.get(&thread) {
            let old = &previous.prompt.params;
            let new = &prompt.params;
            if !matches!(decision, Decision::Accept)
                || previous.turn != turn
                || new.approval_id.is_none()
                || old.item_id != new.item_id
                || old.command != new.command
                || old.cwd != new.cwd
            {
                return Err(invalid());
            }
        }
        if self.commands.cancelling.contains_key(&thread)
            || self.commands.pending.contains_key(&thread)
            || self.commands.seen.len() >= 1024
            || !self.commands.seen.insert(prompt.id.clone())
        {
            return Err(invalid());
        }
        // JSON retains the distinction between a string id and a numeric id.
        let key = serde_json::to_string(&prompt.id).map_err(|_| invalid())?;
        let review = Review {
            thread,
            turn,
            request: ids::request(thread, turn, &key),
            prompt,
            until: Instant::now() + limit,
        };
        self.events.push_back(review.opened());
        self.commands.pending.insert(thread, review);
        Ok(())
    }

    pub(super) fn review_during_interrupt(
        &mut self,
        raw: &str,
        msg: &Value,
        limit: Duration,
        target: &str,
    ) -> Result<()> {
        if identity(&msg["params"]["threadId"])? == target
            || self.events.len() >= super::SESSION_EVENT_BUFFER - 1
        {
            return Err(invalid());
        }
        self.command(raw, msg, limit)
    }

    pub(super) fn observe_review(&mut self, raw: &str, msg: &Value) -> Result<()> {
        if self.commands.pending.is_empty() {
            return Ok(());
        }
        let params = &msg["params"];
        let method = identity(&msg["method"])?;
        match method {
            "thread/closed" | "thread/archived" | "thread/deleted" | "turn/started" | "error" => {
                return Err(invalid());
            }
            "serverRequest/resolved" | "turn/completed" | "item/completed" => {}
            _ => return Ok(()),
        }
        let route = self
            .threads
            .get_mut(identity(&params["threadId"])?)
            .ok_or_else(invalid)?;
        let Some(review) = self.commands.pending.get(&route.id) else {
            return Ok(());
        };
        match method {
            "serverRequest/resolved" => {
                route.connection.receive(raw);
                if !matches!(route.connection.state, State::Active { pending: None, .. }) {
                    return Err(invalid());
                }
            }
            "turn/completed"
                if identity(&params["turn"]["id"])? == review.prompt.params.turn_id => {}
            _ => return Err(invalid()),
        }
        self.events.push_back(review.withdrawn());
        self.commands.pending.remove(&route.id);
        Ok(())
    }
}

impl Profile {
    pub(super) async fn receive_command(
        &mut self,
        limit: Duration,
        interrupting: Option<&str>,
    ) -> Result<()> {
        let read = self.transport.receive_command();
        let raw = if let Some(at) = self.routes.commands.deadline() {
            if at <= Instant::now() {
                return Err(invalid());
            }
            timeout_at(at, read).await.map_err(|_| invalid())??
        } else {
            read.await?
        };
        let msg: Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
        if msg.get("id").is_some() {
            return match interrupting {
                Some(target) => self
                    .routes
                    .review_during_interrupt(&raw, &msg, limit, target),
                None => self.routes.command(&raw, &msg, limit),
            };
        }
        self.routes.observe_review(&raw, &msg)?;
        self.routes.notify(&msg)
    }

    pub(super) async fn answer_command(
        &mut self,
        thread: ThreadId,
        request: RequestId,
        answer: RequestAnswer,
    ) -> Result<()> {
        let review = self
            .routes
            .commands
            .pending
            .get(&thread)
            .ok_or_else(invalid)?;
        if review.request != request || review.until <= Instant::now() {
            return Err(invalid());
        }
        let RequestAnswer::Choose { option } = answer else {
            return Err(invalid());
        };
        let decision = match option.as_str() {
            "accept" => Decision::Accept,
            "decline" => Decision::Decline,
            // Interrupt the parent and wait for a confirmed end. Sending a
            // grant, even a temporary one, is never part of cancellation.
            "cancel" => {
                let native = review.prompt.params.thread_id.clone();
                return self
                    .interrupt(&native, review.turn, Duration::from_secs(5))
                    .await;
            }
            _ => return Err(invalid()),
        };
        let route = self
            .routes
            .threads
            .get_mut(&review.prompt.params.thread_id)
            .ok_or_else(invalid)?;
        if route.id != thread || route.running != Some(review.turn) {
            return Err(invalid());
        }
        let reply = route
            .connection
            .answer(&review.prompt, decision)
            .ok_or_else(invalid)?;
        let body = reply.to_string();
        let write = self.transport.answer_command(&body);
        if let Ok(Ok(())) = timeout_at(review.until, write).await {
            let answered = self
                .routes
                .commands
                .pending
                .remove(&thread)
                .ok_or_else(invalid)?;
            self.routes
                .commands
                .answered
                .insert(thread, (answered, decision));
            Ok(())
        } else {
            self.retire().await;
            Err(invalid())
        }
    }
}

#[cfg(test)]
mod tests;
