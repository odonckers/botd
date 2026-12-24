//! One restricted App Server per profile. Local sessions and fixed probes use separate launchers.
use super::{Connection, Environment, Resume, State, known};
use crate::{account, transport::Transport};
use botd_harness::{
    HarnessError, HarnessEvent, SESSION_EVENT_BUFFER, ThreadDisposition,
    domain::{
        ClosedStatus, Delta, DeltaChannel, HarnessContent, ItemOutcome, ModelId, ThreadId, TurnId,
        TurnOutcome,
    },
    ids,
};
use restricted::Restricted;
use serde_json::{Value, json};
use std::sync::Arc;
use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};
use tokio::time::timeout;

mod approval;
mod commands;
#[cfg(feature = "local-codex")]
mod history;
#[cfg(feature = "local-codex")]
pub(crate) mod local;
#[cfg(all(feature = "offline-codex", target_os = "macos"))]
pub(crate) mod offline;
pub(crate) mod owner;
#[cfg(feature = "local-codex")]
mod project;
mod restricted;
mod runtime;

type Result<T> = std::result::Result<T, HarnessError>;

fn invalid() -> HarnessError {
    HarnessError::Failed("unexpected Codex App Server response".into())
}

fn identity(value: &Value) -> Result<&str> {
    value.as_str().filter(|s| known(s)).ok_or_else(invalid)
}

// Only a failed terminal turn settles the attempt. Intermediate errors
// can be retried by Codex. Never record free-form vendor diagnostics.
fn failure(info: &Value) -> (TurnOutcome, ThreadDisposition) {
    use ThreadDisposition::{Broken, Reusable};
    // A terminal authorization failure invalidates this live session. The
    // next explicit turn must go through launch and account/read again.
    let unauthorized = || {
        (
            TurnOutcome::Failed {
                message: "Codex authorization failed. Check the CLI sign-in on the daemon host before retrying.".into(),
            },
            Broken,
        )
    };
    let failed = |message: &str| {
        (
            TurnOutcome::Failed {
                message: message.into(),
            },
            Reusable,
        )
    };
    if let Some(object) = info.as_object()
        && object.len() == 1
    {
        for key in [
            "httpConnectionFailed",
            "responseStreamConnectionFailed",
            "responseStreamDisconnected",
            "responseTooManyFailedAttempts",
        ] {
            if info[key].is_object() {
                return if info[key]["httpStatusCode"] == 401 {
                    unauthorized()
                } else {
                    failed("Codex connection failed")
                };
            }
        }
    }
    match info.as_str() {
        Some("unauthorized") => unauthorized(),
        Some("modelNotFound") => failed("Codex could not find the requested model"),
        Some("rateLimitExceeded" | "usageLimitExceeded") => failed("Codex usage limit reached"),
        _ => failed("Codex turn failed"),
    }
}

enum AccountMode {
    Offline,
    Owner(ModelId, std::sync::atomic::AtomicBool),
    #[cfg(feature = "local-codex")]
    Local {
        model: ModelId,
        mode: local::LocalProfile,
        _scratch: tempfile::TempDir,
    },
}

impl AccountMode {
    #[cfg(any(test, feature = "owner-check", feature = "local-codex"))]
    fn owner(model: ModelId) -> Self {
        Self::Owner(model, std::sync::atomic::AtomicBool::new(false))
    }

    // This reservation belongs to the launcher. A restarted worker must not
    // accidentally submit the live check again after an uncertain outcome.
    fn reserve(&self, text: &str) -> Result<()> {
        if let Self::Owner(_, sent) = self
            && (text != owner::PROMPT || sent.swap(true, std::sync::atomic::Ordering::AcqRel))
        {
            return Err(HarnessError::Unsupported);
        }
        Ok(())
    }

    fn model(&self) -> &str {
        match self {
            Self::Offline => "gpt-5.4",
            Self::Owner(model, _) => &model.0,
            #[cfg(feature = "local-codex")]
            Self::Local { model, .. } => &model.0,
        }
    }

    #[cfg(feature = "local-codex")]
    fn file_policy(&self) -> Option<crate::transport::FilePolicy> {
        use crate::transport::FilePolicy;
        match self {
            Self::Local {
                mode: local::LocalProfile::Review,
                ..
            } => Some(FilePolicy::Source),
            Self::Local {
                mode: local::LocalProfile::Create,
                ..
            } => Some(FilePolicy::Create),
            Self::Local {
                mode: local::LocalProfile::Edit,
                ..
            } => Some(FilePolicy::Edit),
            Self::Local {
                mode: local::LocalProfile::Check,
                ..
            } => Some(FilePolicy::Check),
            _ => None,
        }
    }

    fn worker_only(&self) -> bool {
        match self {
            #[cfg(feature = "local-codex")]
            Self::Local { mode, .. } => *mode == local::LocalProfile::Worker,
            _ => false,
        }
    }

    fn retains_history(&self) -> bool {
        match self {
            #[cfg(feature = "local-codex")]
            Self::Local { mode, .. } => *mode == local::LocalProfile::Retain,
            _ => false,
        }
    }

    fn ephemeral(&self) -> bool {
        self.signed_in() && !self.retains_history()
    }

    fn signed_in(&self) -> bool {
        !matches!(self, Self::Offline)
    }
}

fn check_account(frame: &str, id: i64, expected: &AccountMode) -> Result<()> {
    match (expected, account::status(frame, id)?) {
        (AccountMode::Offline, account::Status::NotRequired) => Ok(()),
        (mode, account::Status::ChatGpt) if mode.signed_in() => Ok(()),
        (_, account::Status::SignedOut) => Err(HarnessError::SignInRequired),
        _ => Err(invalid()),
    }
}

struct Thread {
    id: ThreadId,
    connection: Connection,
    running: Option<TurnId>,
}

#[derive(Default)]
struct OwnerSession {
    #[cfg(feature = "local-codex")]
    selected_model: Option<ModelId>,
    skill: Option<String>,
    #[cfg(feature = "local-codex")]
    project: Option<project::Project>,
}

#[derive(Default)]
struct Routes {
    // Signed-in profiles admit only one session and retire on its close.
    owner: OwnerSession,
    threads: HashMap<String, Thread>,
    events: VecDeque<HarnessEvent>,
    commands: commands::Reviews,
    expected_file: Option<approval::FileResult>,
}

impl Routes {
    fn bind(&mut self, id: ThreadId, connection: Connection) -> Result<String> {
        let native = connection.thread.clone();
        if self.threads.contains_key(&native) || self.threads.values().any(|t| t.id == id) {
            return Err(invalid());
        }
        self.threads.insert(
            native.clone(),
            Thread {
                id,
                connection,
                running: None,
            },
        );
        Ok(native)
    }

    fn start(&mut self, native: &str, turn: TurnId, reply: &Value) -> Result<()> {
        let thread = self.threads.get_mut(native).ok_or_else(invalid)?;
        if reply["status"] != "inProgress" || !thread.connection.start_turn(identity(&reply["id"])?)
        {
            return Err(invalid());
        }
        thread.running = Some(turn);
        self.events.push_back(HarnessEvent::TurnStarted {
            thread: thread.id,
            turn,
        });
        Ok(())
    }

    fn finish_file(&mut self, thread: ThreadId, turn: TurnId, item: &Value) -> Result<()> {
        let approval::FileResult {
            id,
            path,
            content,
            name,
            success,
            text,
        } = self.expected_file.take().ok_or_else(invalid)?;
        let args = match &content {
            None => json!({"path":path}),
            Some(text) => json!({"path":path,"content":text}),
        };
        if item["id"] != id
            || item["tool"] != name
            || item["arguments"] != args
            || item["success"] != success
            || !item["namespace"].is_null()
        {
            return Err(invalid());
        }
        // A successful write is a local fact, emitted even if the CLI
        // disconnects before acknowledging the result.
        if name == "botd_check" || (success && content.is_some()) {
            return Ok(());
        }
        self.events.push_back(HarnessEvent::Item {
            thread,
            turn,
            item: ids::item(thread, turn, &id),
            content: HarnessContent::Tool {
                name,
                input: json!({"path":path}),
            },
            outcome: Some(ItemOutcome {
                status: if success {
                    ClosedStatus::Completed
                } else {
                    ClosedStatus::Failed
                },
                result: Some(botd_harness::domain::ItemResult::Tool {
                    output: json!([{"type":"inputText","text":text}]),
                    is_error: !success,
                }),
            }),
        });
        Ok(())
    }

    fn notify_during_call(&mut self, frame: &Value, msg: &Value) -> Result<()> {
        // App Server can echo the user's input before acknowledging the turn.
        // This produces no event. Never discard output or settle a turn before
        // we have its native ID.
        let params = &msg["params"];
        if frame["method"] == "turn/start" && params["threadId"] == frame["params"]["threadId"] {
            match msg["method"].as_str() {
                Some("item/completed") if params["item"]["type"] == "userMessage" => {
                    identity(&params["turnId"])?;
                    identity(&params["item"]["id"])?;
                }
                Some("item/agentMessage/delta" | "item/completed" | "turn/completed") => {
                    return Err(invalid());
                }
                _ => {}
            }
        }
        self.notify(msg)?;
        if self.events.len() >= SESSION_EVENT_BUFFER {
            return Err(invalid());
        }
        Ok(())
    }

    fn notify(&mut self, frame: &Value) -> Result<()> {
        let method = identity(&frame["method"])?;
        if !matches!(
            method,
            "item/agentMessage/delta" | "item/completed" | "turn/completed"
        ) {
            return Ok(());
        }
        let p = &frame["params"];
        let Some(route) = self.threads.get_mut(identity(&p["threadId"])?) else {
            return Ok(());
        };
        let State::Active { turn: native, .. } = &route.connection.state else {
            return Ok(());
        };
        let completed = method == "turn/completed";
        if identity(if completed {
            &p["turn"]["id"]
        } else {
            &p["turnId"]
        })? != native
        {
            return Ok(());
        }
        let thread = route.id;
        let turn = route.running.ok_or_else(invalid)?;
        let event = match method {
            "item/agentMessage/delta" => HarnessEvent::Delta(Delta {
                thread,
                turn,
                item: ids::item(thread, turn, identity(&p["itemId"])?),
                channel: DeltaChannel::AssistantText,
                text: p["delta"].as_str().ok_or_else(invalid)?.into(),
            }),
            "item/completed" => {
                let item = &p["item"];
                match identity(&item["type"])? {
                    "userMessage" | "reasoning" => return Ok(()),
                    "commandExecution" => {
                        self.events
                            .extend(self.commands.result(thread, turn, item)?);
                        return Ok(());
                    }
                    "dynamicToolCall" => return self.finish_file(thread, turn, item),
                    "agentMessage" => {}
                    _ => return Err(invalid()),
                }
                HarnessEvent::Item {
                    thread,
                    turn,
                    item: ids::item(thread, turn, identity(&item["id"])?),
                    content: HarnessContent::AssistantMessage {
                        text: item["text"].as_str().ok_or_else(invalid)?.into(),
                    },
                    outcome: Some(ItemOutcome {
                        status: ClosedStatus::Completed,
                        result: None,
                    }),
                }
            }
            _ => {
                if self.expected_file.is_some() {
                    return Err(invalid());
                }
                let (outcome, disposition) = match identity(&p["turn"]["status"])? {
                    "completed" => (TurnOutcome::Completed, ThreadDisposition::Reusable),
                    "interrupted" => (TurnOutcome::Interrupted, ThreadDisposition::Reusable),
                    "failed" => failure(&p["turn"]["error"]["codexErrorInfo"]),
                    _ => return Err(invalid()),
                };
                self.commands.end(thread, &outcome)?;
                route.connection.end_turn();
                route.running = None;
                #[cfg(feature = "local-codex")]
                if let Some(project) = &mut self.owner.project {
                    project.reviewed = None;
                }
                HarnessEvent::TurnEnded {
                    thread,
                    turn,
                    outcome,
                    disposition,
                    prompt_dropped: false,
                }
            }
        };
        self.events.push_back(event);
        Ok(())
    }

    fn retire(&mut self) {
        self.commands.withdraw_all(&mut self.events);
        for (_, thread) in self.threads.drain() {
            if let Some(turn) = thread.running {
                self.events.push_back(HarnessEvent::TurnEnded {
                    thread: thread.id,
                    turn,
                    disposition: ThreadDisposition::Broken,
                    prompt_dropped: false,
                    outcome: TurnOutcome::Failed {
                        message: "Codex App Server stopped. Retry the turn.".into(),
                    },
                });
            }
        }
    }
}

struct Profile {
    transport: Transport,
    restriction: Arc<Restricted>,
    id: i64,
    routes: Routes,
    pending: Option<approval::Pending>,
}

impl Profile {
    async fn launch(restriction: Arc<Restricted>) -> Result<Self> {
        let transport = restriction.spawn().await?;
        let mut profile = Self {
            transport,
            restriction,
            id: 0,
            routes: Routes::default(),
            pending: None,
        };
        let hello = profile
            .call(
                "initialize",
                json!({
                    "clientInfo":{"name":"botd","version":env!("CARGO_PKG_VERSION")},
                    "capabilities":{"experimentalApi":true}
                }),
            )
            .await?;
        if profile.restriction.account.signed_in()
            && !hello["result"]["userAgent"].as_str().is_some_and(|agent| {
                agent
                    .split_whitespace()
                    .any(|part| part.ends_with("/0.179.0"))
            })
        {
            profile.retire().await;
            return Err(HarnessError::Failed("expected Codex 0.179.0".into()));
        }
        drop(hello);
        profile
            .transport
            .send(r#"{"method":"initialized"}"#)
            .await?;
        let id = profile.id + 1;
        let raw = profile.exchange(account::request(id)).await?;
        if let Err(error) = check_account(&raw, id, &profile.restriction.account) {
            profile.retire().await;
            return Err(error);
        }
        if profile.restriction.account.signed_in() {
            let settings = profile
                .call("config/read", json!({"includeLayers":false}))
                .await?;
            if let Err(error) = owner::settings(&settings["result"]["config"]) {
                profile.retire().await;
                return Err(error);
            }
        }
        Ok(profile)
    }

    async fn retire(&mut self) {
        if let Some(p) = self.pending.take() {
            self.routes.events.push_back(p.withdrawn());
        }
        self.routes.retire();
        self.transport.shutdown().await;
    }

    async fn exchange(&mut self, frame: Value) -> Result<String> {
        self.id += 1;
        let rpc = async {
            self.transport.send(&frame.to_string()).await?;
            let interrupt = self
                .restriction
                .command_limit
                .filter(|_| frame["method"] == "turn/interrupt");
            loop {
                let raw = if interrupt.is_some() {
                    self.transport.receive_interrupt().await?
                } else {
                    self.transport.receive().await?
                };
                let msg: Value = serde_json::from_str(&raw).map_err(|_| invalid())?;
                // Server requests and our interrupt can use the same numeric
                // id. A request cannot acknowledge the interrupt.
                if let Some(limit) = interrupt
                    && msg.get("id").is_some()
                    && msg.get("method").is_some()
                {
                    let target = identity(&frame["params"]["threadId"])?;
                    self.routes
                        .review_during_interrupt(&raw, &msg, limit, target)?;
                    continue;
                }
                if msg.get("id").is_some() {
                    if msg["id"] != self.id
                        || !msg["result"].is_object()
                        || msg.get("error").is_some()
                    {
                        return Err(invalid());
                    }
                    return Ok(raw);
                }
                if self.restriction.command_limit.is_some() {
                    self.routes.observe_review(&raw, &msg)?;
                }
                self.routes.notify_during_call(&frame, &msg)?;
            }
        };
        let result = timeout(Duration::from_secs(15), rpc)
            .await
            .unwrap_or(Err(HarnessError::SessionStopped));
        if result.is_err() {
            self.retire().await;
        }
        result
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let raw = self
            .exchange(json!({"id":self.id+1,"method":method,"params":params}))
            .await?;
        serde_json::from_str(&raw).map_err(|_| invalid())
    }

    async fn create(&mut self, id: ThreadId, ephemeral: bool) -> Result<String> {
        if self.command_root().is_some() && (ephemeral || self.restriction.sample.is_some()) {
            return Err(invalid());
        }
        if self.restriction.account.signed_in() {
            if ephemeral != self.restriction.account.ephemeral()
                || self.restriction.sample.is_some()
            {
                return Err(invalid());
            }
            // Preserve the CLI's vendor instructions. Never install fixture tools.
            let mut params = self.settings(ephemeral);
            params["modelProvider"] = json!("openai");
            if let Some(skill) = &self.routes.owner.skill {
                params["developerInstructions"] = json!(skill);
            }
            params["selectedCapabilityRoots"] = json!([]);
            return self.bind_new(id, params).await;
        }
        let mut params = self.settings(ephemeral);
        if ephemeral {
            params["isolatedDynamicTools"] = json!(true);
            params["dynamicTools"] = json!([]);
            params["selectedCapabilityRoots"] = json!([]);
            params["baseInstructions"] = json!("Answer in text.");
            params["developerInstructions"] = json!("No tools.");
        }
        if self.restriction.sample.is_some() {
            params["dynamicTools"] = json!([{
                "type":"function","name":"botd_read","description":"Read the test sample",
                "inputSchema":{"type":"object","additionalProperties":false,
                    "required":["path"],"properties":{"path":{"type":"string","enum":["sample"]}}}
            }]);
        }
        self.bind_new(id, params).await
    }

    fn command_root(&self) -> Option<&str> {
        self.restriction
            .command_limit
            .map(|_| self.restriction.home())
    }

    fn environments(&self) -> Value {
        match self.command_root() {
            Some(root) => {
                json!([{"environmentId":"local","cwd":root,"runtimeWorkspaceRoots":[root]}])
            }
            None => json!([]),
        }
    }

    fn model(&self) -> &str {
        #[cfg(feature = "local-codex")]
        if let Some(model) = &self.routes.owner.selected_model {
            return &model.0;
        }
        self.restriction.account.model()
    }

    fn settings(&self, ephemeral: bool) -> Value {
        json!({
            "cwd":self.restriction.home(),"model":self.model(),"ephemeral":ephemeral,
            "approvalPolicy":"untrusted","approvalsReviewer":"user",
            "sandbox":"read-only","environments":self.environments()
        })
    }

    async fn bind_new(&mut self, id: ThreadId, params: Value) -> Result<String> {
        #[cfg(feature = "local-codex")]
        let params = if let Some(project) = &self.routes.owner.project {
            let mut params = params;
            if params["ephemeral"] != true
                || self.command_root().is_some()
                || self.restriction.sample.is_some()
            {
                return Err(invalid());
            }
            params["dynamicTools"] = match project.policy {
                crate::transport::FilePolicy::Create => {
                    json!([project::tool(), project::create_tool()])
                }
                crate::transport::FilePolicy::Edit => {
                    json!([project::tool(), project::edit_tool()])
                }
                crate::transport::FilePolicy::Check => {
                    json!([project::tool(), project::edit_tool(), project::check_tool()])
                }
                crate::transport::FilePolicy::Source => json!([project::tool()]),
                crate::transport::FilePolicy::Sample => return Err(invalid()),
            };
            params
        } else {
            params
        };
        let request_id = self.id + 1;
        let raw = self
            .exchange(json!({"id":request_id,"method":"thread/start","params":params}))
            .await?;
        #[cfg(feature = "local-codex")]
        if self.restriction.account.retains_history()
            && let Err(error) = self.check_history(&raw, "openai", false)
        {
            self.retire().await;
            return Err(error);
        }
        if self.restriction.account.ephemeral()
            && let Err(error) = owner::check(&raw, self.restriction.home(), self.model())
        {
            self.retire().await;
            return Err(error);
        }
        self.bind_started(id, request_id, &raw)
    }

    fn bind_started(&mut self, id: ThreadId, request_id: i64, raw: &str) -> Result<String> {
        let reply: Value = serde_json::from_str(raw).map_err(|_| invalid())?;
        let native = identity(&reply["result"]["thread"]["id"])?;
        let guard = Resume {
            id: request_id,
            thread: native.into(),
        };
        self.routes.bind(
            id,
            guard
                .finish_at(raw, self.command_root())
                .ok_or_else(invalid)?,
        )
    }

    async fn resume(&mut self, id: ThreadId, native: &str) -> Result<String> {
        if self.routes.threads.contains_key(native) {
            return Err(invalid());
        }
        let (guard, frame) = Resume::request(self.id + 1, native).ok_or_else(invalid)?;
        let raw = self.exchange(frame).await?;
        if let Some(root) = self.command_root() {
            let connection = guard.finish_at(&raw, Some(root)).ok_or_else(invalid)?;
            return self.routes.bind(id, connection);
        }
        let thread = guard.checked(&raw).ok_or_else(invalid)?.thread;
        let connection = match thread.environments.as_slice() {
            [] => guard.finish(&raw),
            [
                Environment {
                    id: environment_id,
                    cwd,
                    runtime_workspace_roots,
                },
            ] if environment_id == "local"
                && cwd == self.restriction.home()
                && runtime_workspace_roots.as_slice() == [self.restriction.home()] =>
            {
                // This home is OS-confined before the first RPC. Never bind the
                // restored thread. Require a separate full, strict resume reply.
                self.call(
                    "thread/settings/update",
                    json!({"threadId":native,"environments":[]}),
                )
                .await?;
                let (second, frame) = Resume::request(self.id + 1, native).ok_or_else(invalid)?;
                second.finish(&self.exchange(frame).await?)
            }
            _ => None,
        };
        self.routes.bind(id, connection.ok_or_else(invalid)?)
    }

    async fn start(&mut self, native: &str, turn: TurnId, text: &str) -> Result<()> {
        if self
            .routes
            .threads
            .get(native)
            .is_none_or(|t| t.running.is_some())
        {
            return Err(invalid());
        }
        let reply = self
            .call(
                "turn/start",
                json!({"threadId":native,"environments": self.environments(),"input":[{"type":"text","text":text}]}),
            )
            .await?;
        if let Err(err) = self.routes.start(native, turn, &reply["result"]["turn"]) {
            self.retire().await;
            return Err(err);
        }
        Ok(())
    }

    async fn pump(&mut self, interrupting: Option<&str>) -> Result<()> {
        if let Some((policy, limit)) = self.file_policy()
            && self.routes.threads.values().any(|r| r.running.is_some())
        {
            return self.next_file_event(policy, limit).await;
        }
        if let Some(limit) = self.restriction.command_limit {
            return self.receive_command(limit, interrupting).await;
        }
        let raw = self.transport.receive().await?;
        let msg = serde_json::from_str(&raw).map_err(|_| invalid())?;
        self.routes.notify(&msg)
    }

    async fn next(&mut self) -> Result<HarnessEvent> {
        loop {
            if let Some(event) = self.routes.events.pop_front() {
                return Ok(event);
            }
            if self.pump(None).await.is_err() {
                self.retire().await;
                return self
                    .routes
                    .events
                    .pop_front()
                    .ok_or(HarnessError::SessionStopped);
            }
        }
    }

    async fn interrupt(&mut self, native: &str, turn: TurnId, limit: Duration) -> Result<()> {
        let route = self.routes.threads.get(native).ok_or_else(invalid)?;
        let State::Active { turn: actual, .. } = &route.connection.state else {
            return Err(invalid());
        };
        if route.running != Some(turn) {
            return Err(invalid());
        }
        if self.pending.is_some() {
            return self.cancel_file(route.id, turn).await;
        }
        let params = json!({"threadId":native,"turnId":actual});
        self.routes
            .commands
            .interrupt(route.id, &mut self.routes.events);
        let stop = async {
            self.call("turn/interrupt", params).await?;
            while self.routes.threads[native].running.is_some() {
                self.pump(Some(native)).await?;
                if self.routes.events.len() >= SESSION_EVENT_BUFFER {
                    return Err(invalid());
                }
            }
            Ok(())
        };
        let result = timeout(limit, stop)
            .await
            .unwrap_or(Err(HarnessError::InterruptTimeout));
        if result.is_err() {
            self.retire().await;
        }
        result
    }
}

#[cfg(test)]
mod tests;
