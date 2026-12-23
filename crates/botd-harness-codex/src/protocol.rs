//! App Server 0.179.0 subset. Resume requires experimental `thread.environments`
//! because a restart can restore local access. An empty list describes only the
//! resumed thread. It cannot guarantee approval before every command.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc};

#[cfg_attr(
    all(test, not(target_os = "macos")),
    allow(dead_code, reason = "Only the macOS fixture can launch the driver")
)]
pub(crate) mod driver;

fn known(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

struct Resume {
    id: i64,
    thread: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    id: i64,
    result: Resumed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Resumed {
    runtime_workspace_roots: Option<Vec<String>>,
    cwd: Option<String>,
    thread: Thread,
    approval_policy: String,
    approvals_reviewer: String,
    sandbox: Sandbox,
}

#[derive(Deserialize)]
struct Thread {
    cwd: Option<String>,
    id: String,
    environments: Vec<Environment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Environment {
    #[serde(rename = "environmentId")]
    id: String,
    cwd: String,
    runtime_workspace_roots: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sandbox {
    r#type: String,
    #[serde(default, rename = "networkAccess")]
    network: bool,
}

impl Resume {
    fn request(id: i64, thread: &str) -> Option<(Self, Value)> {
        if !known(thread) {
            return None;
        }
        let frame = json!({"id":id,"method":"thread/resume","params":{
            "threadId":thread,"approvalPolicy":"untrusted","approvalsReviewer":"user",
            "sandbox":"read-only"
        }});
        Some((
            Self {
                id,
                thread: thread.to_owned(),
            },
            frame,
        ))
    }

    fn checked(&self, frame: &str) -> Option<Resumed> {
        // Serde also accepts positional arrays for structs. Require JSON objects,
        // then decode the original bytes so duplicate fields are still rejected.
        let wire: Value = serde_json::from_str(frame).ok()?;
        if !wire["result"]["thread"].is_object()
            || !wire["result"]["sandbox"].is_object()
            || wire["result"]["thread"]["environments"]
                .as_array()?
                .iter()
                .any(|env| !env.is_object())
        {
            return None;
        }
        let reply: Reply = serde_json::from_str(frame).ok()?;
        let result = reply.result;
        if reply.id != self.id
            || result.thread.id != self.thread
            || result.approval_policy != "untrusted"
            || result.approvals_reviewer != "user"
            || result.sandbox.r#type != "readOnly"
            || result.sandbox.network
        {
            return None;
        }
        Some(result)
    }

    fn finish(self, frame: &str) -> Option<Connection> {
        self.finish_at(frame, None)
    }

    // Only the confined command fixture may opt in to a local workspace.
    // Validate the reply before the first turn, including on resume.
    fn finish_at(self, frame: &str, root: Option<&str>) -> Option<Connection> {
        let reply = self.checked(frame)?;
        match (root, reply.thread.environments.as_slice()) {
            (None, []) => {}
            (Some(path), [env])
                if path.starts_with('/')
                    && known(path)
                    && reply.cwd.as_deref() == Some(path)
                    && reply.runtime_workspace_roots.as_deref()? == [path]
                    && reply.thread.cwd.as_deref() == Some(path)
                    && env.id == "local"
                    && env.cwd == path
                    && env.runtime_workspace_roots.as_slice() == [path] => {}
            _ => return None,
        }
        Some(Connection {
            command_root: root.map(str::to_owned),
            thread: self.thread,
            requests: HashSet::new(),
            callbacks: HashSet::new(),
            turns: HashSet::new(),
            state: State::Idle,
        })
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(untagged)]
enum RpcId {
    Number(i64),
    Text(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prompt {
    id: RpcId,
    method: String,
    params: Params,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Params {
    thread_id: String,
    turn_id: String,
    item_id: String,
    approval_id: Option<String>,
    command: String,
    #[serde(default = "command_kind")]
    kind: String,
    started_at_ms: i64,
    cwd: Option<String>,
    reason: Option<String>,
    environment_id: Option<String>,
    available_decisions: Option<Vec<Value>>,
    command_actions: Option<Vec<Value>>,
    proposed_execpolicy_amendment: Option<Vec<String>>,
}

impl Params {
    fn offers(&self, name: &str) -> bool {
        self.available_decisions
            .as_ref()
            .is_none_or(|choices| choices.iter().any(|choice| choice == name))
    }

    fn supported(&self) -> bool {
        // Older prompts omit the decision list. Do not infer a layout for
        // newer metadata without an explicit local environment and choices.
        let Some(choices) = &self.available_decisions else {
            return self.environment_id.is_none()
                && self.command_actions.is_none()
                && self.proposed_execpolicy_amendment.is_none();
        };
        if self.environment_id.as_deref() != Some("local") || !self.offers("cancel") {
            return false;
        }
        // commandActions is a display hint. Only the original command and
        // working directory appear in the prompt. Never echo an amendment.
        let mut offered = HashSet::new();
        let mut amendment = None;
        for choice in choices {
            match choice.as_str() {
                Some(name @ ("accept" | "decline" | "cancel" | "acceptForSession"))
                    if offered.insert(name) => {}
                None if amendment.is_none() => {
                    let Some(prefix) = &self.proposed_execpolicy_amendment else {
                        return false;
                    };
                    if prefix.is_empty()
                        || *choice
                            != json!({"acceptWithExecpolicyAmendment":{"execpolicy_amendment":prefix}})
                    {
                        return false;
                    }
                    amendment = Some(prefix);
                }
                _ => return false,
            }
        }
        amendment == self.proposed_execpolicy_amendment.as_ref()
    }
}

fn command_kind() -> String {
    "command".to_owned()
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum Decision {
    Accept,
    Decline,
    Cancel,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolution {
    method: String,
    params: Resolved,
    #[serde(default, rename = "emittedAtMs")]
    _timestamp: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Resolved {
    thread_id: String,
    request_id: RpcId,
}

enum State {
    Idle,
    Active {
        turn: String,
        pending: Option<Arc<Prompt>>,
    },
    Closed,
}

struct Connection {
    command_root: Option<String>,
    thread: String,
    requests: HashSet<RpcId>,
    callbacks: HashSet<(String, String, Option<String>)>,
    turns: HashSet<String>,
    state: State,
}

impl Connection {
    // The caller supplies the confirmed turn/start identity before routing requests.
    fn start_turn(&mut self, turn: &str) -> bool {
        if !matches!(self.state, State::Idle) || !known(turn) || !self.turns.insert(turn.to_owned())
        {
            self.disconnect();
            return false;
        }
        self.state = State::Active {
            turn: turn.to_owned(),
            pending: None,
        };
        true
    }

    fn end_turn(&mut self) {
        if matches!(self.state, State::Active { .. }) {
            self.state = State::Idle;
        }
    }

    fn disconnect(&mut self) {
        self.state = State::Closed;
    }

    fn receive(&mut self, frame: &str) -> Option<Arc<Prompt>> {
        // Invalid or ambiguous frames retire the connection and its pending prompt.
        let State::Active { turn, pending } = std::mem::replace(&mut self.state, State::Closed)
        else {
            return None;
        };
        let wire: Value = serde_json::from_str(frame).ok()?;
        if !wire["params"].is_object() {
            return None;
        }
        if let Some(prompt) = pending {
            let resolution: Resolution = serde_json::from_str(frame).ok()?;
            if resolution.method == "serverRequest/resolved"
                && resolution.params.thread_id == self.thread
                && resolution.params.request_id == prompt.id
            {
                self.state = State::Active {
                    turn,
                    pending: None,
                };
            }
            return None;
        }
        let prompt: Prompt = serde_json::from_str(frame).ok()?;
        let p = &prompt.params;
        if prompt.method != "item/commandExecution/requestApproval"
            || matches!(&prompt.id, RpcId::Text(id) if !known(id))
            || p.thread_id != self.thread
            || p.turn_id != turn
            || !known(&p.item_id)
            || p.approval_id.as_deref().is_some_and(|id| !known(id))
            || !known(&p.command)
            || p.command.trim().eq_ignore_ascii_case("unknown")
            || self.command_root.as_deref().is_some_and(|root| {
                p.environment_id.as_deref() != Some("local") || p.cwd.as_deref() != Some(root)
            })
            || !p.supported()
            || p.kind != "command"
            || p.started_at_ms < 0
            || p.cwd.as_deref().is_some_and(|cwd| !known(cwd))
            || p.reason.as_deref().is_some_and(|reason| !known(reason))
            || !self.requests.insert(prompt.id.clone())
            || !self
                .callbacks
                .insert((p.turn_id.clone(), p.item_id.clone(), p.approval_id.clone()))
        {
            return None;
        }
        let prompt = Arc::new(prompt);
        self.state = State::Active {
            turn,
            pending: Some(prompt.clone()),
        };
        Some(prompt)
    }

    fn answer(&mut self, displayed: &Arc<Prompt>, decision: Decision) -> Option<Value> {
        // Only the immutable prompt issued here can authorize this callback,
        // even when a new connection repeats every wire field.
        let State::Active { pending, .. } = &mut self.state else {
            return None;
        };
        if !Arc::ptr_eq(pending.as_ref()?, displayed)
            || !displayed.params.offers(match decision {
                Decision::Accept => "accept",
                Decision::Decline => "decline",
                Decision::Cancel => "cancel",
            })
        {
            return None;
        }
        *pending = None;
        if matches!(decision, Decision::Cancel) {
            self.disconnect();
        }
        Some(json!({"id":displayed.id,"result":{"decision":decision}}))
    }
}

#[cfg(test)]
mod tests;
