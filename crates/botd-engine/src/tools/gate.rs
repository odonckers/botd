//! Steps that wait for the person: an agent's call held by `ask_before`,
//! and the step done once the person says yes.
//!
//! A held call raises an approval, a decision whose question is the whole
//! step and whose options are `approve` and `deny`, on the caller's own
//! thread. The agent is told the step waits. When the person approves, the
//! thread owes an effect, which calls [`Engine::release`]: the same tool,
//! with the same arguments, checked against the bot's file as it is then,
//! and done only if it still reads as the person read it. The ids it makes
//! come from the decision, so a retry does it once.

use botd_domain::{DecisionId, EngineCommand, Gate, Raise, TaskId, ThreadId};
use serde::Serialize;
use serde_json::{Value, json};

use super::caller::CallKey;
use super::{AgentTool, Caller, ToolError, refuse};
use crate::{Engine, effects};

/// What a step is held for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    /// Nothing but the bot's own `ask_before` holds it.
    Free,
    /// It waits for the person's yes whatever the bot's file says. The
    /// sentence says why, as the person reads it.
    Waits(String),
    /// It is not done, and no yes would make it so.
    Denied(String),
}

/// A call that waits for the person, on the decision that holds it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Held {
    pub(super) decision: DecisionId,
}

impl Held {
    /// What the agent reads when its call is held.
    pub(super) fn reply(self) -> Value {
        json!({
            "waiting": true,
            "decision": self.decision,
            "note": "The person has to say yes first. Go on with other work: you are told what came of it.",
        })
    }
}

impl Engine {
    /// Holds the call for the person's yes when the bot's file says to, and
    /// says which decision holds it. `None` when the call goes ahead: the
    /// step is not held, or the person already approved this very call, in
    /// which case the step must still read as the person read it. `what` is
    /// the whole step, as the person reads it.
    pub(super) async fn gated(
        &self,
        caller: &Caller,
        tool: AgentTool,
        call: &impl Serialize,
        task: Option<TaskId>,
        what: String,
    ) -> Result<Option<Held>, ToolError> {
        self.hold(caller, tool, call, task, what, Verdict::Free)
            .await
    }

    /// Holds the call as [`Engine::gated`] does, and also when `verdict` says
    /// it waits whatever the bot's file says, as a change to access does.
    /// A denied step is refused.
    pub(super) async fn hold(
        &self,
        caller: &Caller,
        tool: AgentTool,
        call: &impl Serialize,
        task: Option<TaskId>,
        what: String,
        verdict: Verdict,
    ) -> Result<Option<Held>, ToolError> {
        let Some((step, gated)) = tool.facts().held_as else {
            return Ok(None);
        };
        if let Verdict::Denied(why) = verdict {
            return refuse(why);
        }
        if let CallKey::Approved(decision) = caller.key {
            return approved_as_read(caller, decision, &what);
        }
        if verdict == Verdict::Free && !caller.holds(step, gated) {
            return Ok(None);
        }
        let arguments = serde_json::to_value(call).map_err(|_| ToolError::Unavailable)?;
        let source = caller.source(&[tool.name().as_bytes(), arguments.to_string().as_bytes()]);
        let decision =
            DecisionId::from_uuid(effects::derived("approval", caller.thread, source).as_uuid());
        let command = EngineCommand::RaiseDecision {
            decision,
            question: what,
            raise: Raise::Approval {
                task,
                gate: Gate {
                    tool: gated,
                    arguments,
                    // What the step carries on is what led to the turn that
                    // asked for it, not to the turn that does it.
                    hops: caller.hops,
                },
            },
        };
        let id = effects::derived("approve", caller.thread, source);
        self.thread_fact(caller, caller.thread, id, command).await?;
        Ok(Some(Held { decision }))
    }

    /// Does the step the person approved, as `thread`, and says what came of
    /// it, for the thread to read. A step that cannot be done now is an
    /// answer too, with the reason. `Err` when botd could not try, which
    /// leaves the effect to be tried again.
    pub(crate) async fn release(
        &self,
        thread: ThreadId,
        decision: DecisionId,
        gate: Gate,
        origin: &botd_domain::Origin,
    ) -> Result<String, ToolError> {
        let seat = match self.seat(thread).await {
            Ok(seat) => seat,
            Err(error) => return settled(error),
        };
        let Some(tool) = AgentTool::released(gate.tool) else {
            return Ok(not_done("this version of botd does not know that step."));
        };
        if !seat.audience.allows(tool) {
            return Ok(not_done("this thread may no longer call that tool."));
        }
        let caller = match seat.approved(self, decision, gate.hops, origin).await {
            Ok(caller) => caller,
            Err(error) => return settled(error),
        };
        match self.run_tool(&caller, tool, Some(gate.arguments)).await {
            Ok(done) => Ok(format!("Approved, and done: {done}")),
            Err(error) => settled(error),
        }
    }
}

/// A call the person approved goes ahead only if the decision on the
/// caller's thread says they approved it, and the step reads as it did when
/// they said yes: what is done is exactly what was shown.
fn approved_as_read(
    caller: &Caller,
    decision: DecisionId,
    now: &str,
) -> Result<Option<Held>, ToolError> {
    let shown = caller
        .stream
        .thread()
        .and_then(|t| t.decision(decision))
        .filter(|d| d.approved())
        .map(botd_domain::Decision::question);
    match shown {
        Some(shown) if shown == now => Ok(None),
        Some(_) => refuse(
            "The step would not read as it did when the person approved it, so it was not done. \
             Ask again if you still want it.",
        ),
        None => refuse("The person's approval is not on this thread, so nothing was done."),
    }
}

/// What the thread reads of a step that was refused when the person approved
/// it. A step botd could not try is left to be tried again.
fn settled(error: ToolError) -> Result<String, ToolError> {
    match error {
        ToolError::Unavailable => Err(ToolError::Unavailable),
        refused => Ok(not_done(&refused.to_string())),
    }
}

fn not_done(why: &str) -> String {
    format!("Approved, but it could not be done: {why}")
}
