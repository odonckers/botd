//! Steps that wait for the person: an agent's call held by `ask_before`,
//! and the step done once the person says yes.
//!
//! A held call raises an approval, a decision whose question is the whole
//! step and whose options are `approve` and `deny`, on the caller's own
//! thread. The agent is told the step waits. When the person approves, the
//! thread owes an effect, which calls [`Engine::release`]: the same tool,
//! with the same arguments, checked against the bot's file as it is then.
//! The ids it commits under come from the decision, so a retry does it once.

use botd_domain::{APPROVE, DENY, DecisionId, EngineCommand, Gate, Raise, TaskId, ThreadId};
use serde::Serialize;
use serde_json::{Value, json};

use super::{AgentTool, Caller, ToolError, call_source};
use crate::{Engine, effects};

impl Caller {
    /// Whether the bot's `ask_before` holds the tool for approval.
    fn holds(&self, tool: AgentTool) -> bool {
        let access = &self.decl.access;
        tool.step()
            .is_some_and(|step| access.ask_before.contains(&step))
            || (tool == AgentTool::CreateBot && access.create_bots.as_str() == "ask")
    }
}

impl Engine {
    /// Holds the call for the person's yes when the bot's file says to, and
    /// answers what the agent reads: that the step waits, and on which
    /// decision. `None` when the call goes ahead: the step is not held, or
    /// the person already approved this very call. `what` is the whole step,
    /// as the person reads it.
    pub(super) async fn gated(
        &self,
        caller: &Caller,
        tool: AgentTool,
        call: &impl Serialize,
        task: Option<TaskId>,
        what: String,
    ) -> Result<Option<Value>, ToolError> {
        if caller.released.is_some() || !caller.holds(tool) {
            return Ok(None);
        }
        let arguments = serde_json::to_value(call).map_err(|_| ToolError::Unavailable)?;
        let source = call_source(
            caller,
            &[tool.name().as_bytes(), arguments.to_string().as_bytes()],
        );
        let decision =
            DecisionId::from_uuid(effects::derived("approval", caller.thread, source).as_uuid());
        let command = EngineCommand::RaiseDecision {
            decision,
            question: what,
            raise: Raise::Question {
                task,
                options: vec![APPROVE.to_owned(), DENY.to_owned()],
                gate: Some(Gate {
                    tool: tool.name().to_owned(),
                    arguments,
                    hops: caller.hops,
                }),
            },
        };
        let id = effects::derived("approve", caller.thread, source);
        self.thread_fact(caller, caller.thread, id, command).await?;
        Ok(Some(json!({
            "waiting": true,
            "decision": decision,
            "note": "The person has to say yes first. Go on with other work: you are told what came of it.",
        })))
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
    ) -> Result<String, ToolError> {
        let mut caller = match self.caller(thread).await {
            Ok(caller) => caller,
            Err(ToolError::Refused(why)) => return Ok(not_done(&why)),
            Err(unavailable) => return Err(unavailable),
        };
        caller.released = Some(decision);
        caller.hops = gate.hops;
        let Some(tool) = AgentTool::named(&gate.tool) else {
            return Ok(not_done("botd no longer has that tool."));
        };
        if !caller.audience.allows(tool) {
            return Ok(not_done("this thread may no longer call that tool."));
        }
        match self.run_tool(&caller, tool, Some(gate.arguments)).await {
            Ok(done) => Ok(format!("Approved, and done: {done}")),
            Err(ToolError::Refused(why)) => Ok(not_done(&why)),
            Err(unavailable) => Err(unavailable),
        }
    }
}

fn not_done(why: &str) -> String {
    format!("Approved, but it could not be done: {why}")
}
