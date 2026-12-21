//! One ACP agent process hosting one thread.
//!
//! The process starts in [`ensure_thread`](HarnessSession::ensure_thread),
//! not when the session opens: the tools an agent may use are fixed by its
//! environment, so they are known only then. The session then speaks ACP on
//! the process's pipes, and a reader task maps what the agent writes.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_harness::domain::{
    ApprovalAction, ModelSelection, NativeThreadRef, PermissionMode, RequestAnswer, RequestDetails,
    RequestId, RequestOption, ThreadId, Tools, TurnId, TurnOutcome,
};
use botd_harness::{
    BoxFuture, EnsureThread, FirstPromptIntro, ForkThread, HarnessError, HarnessEvent,
    HarnessSession, OwnedProcess, RollbackTarget, SESSION_EVENT_BUFFER, Session, SessionStatus,
    Skill, Stderr, SteerInput, ThreadDisposition, ToolEndpoint, TurnInput, ids,
};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::agent_process::{Reader, Spawn, decline};
use crate::agents::AcpAgent;
use crate::files::Files;
use crate::transport::{CallError, Inbound, Transport};
use crate::turn::Mapper;
use crate::wire::{
    self, AUTH_REQUIRED, Initialized, Opened, PermissionRequest, PromptResult, SessionNotification,
    Update,
};

/// How long a closing session lets the agent exit once its input closes.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// How long the reader waits for an exited process's stderr to drain.
const STDERR_DRAIN: Duration = Duration::from_millis(200);

/// How often an interrupt repeats `session/cancel` while the turn runs on.
/// An agent that has not yet begun the prompt it was just sent ignores a
/// cancel, so one sent right after the prompt can be lost.
const CANCEL_AGAIN: Duration = Duration::from_millis(500);

/// What a session needs to start its process.
pub struct Launch {
    pub spawn: Arc<Spawn>,
    pub agent: &'static AcpAgent,
    pub cwd: PathBuf,
    /// botd's tool endpoint, when the thread has one.
    pub tools: Option<ToolEndpoint>,
    /// The know-how botd hands the agent. ACP has no system prompt and no
    /// place for a skill, so a new session gets it as a block ahead of its
    /// first prompt, and a session it resumes already has it.
    pub skills: Vec<Skill>,
}

/// The thread the process hosts, and the settings it runs with now.
struct Hosted {
    thread: ThreadId,
    native: String,
    /// What `session/new` or `session/load` said, with the config options
    /// refreshed by each change.
    opened: Opened,
    /// `None` when the agent is in a mode botd has no name for.
    mode: Option<PermissionMode>,
}

struct PendingPermission {
    rpc_id: Value,
    options: Vec<String>,
}

struct Inner {
    evidence: Mutex<botd_harness::ApprovalEvidence>,
    launch: Launch,
    transport: Mutex<Option<Arc<Transport>>>,
    hosted: Mutex<Option<Hosted>>,
    mapper: Mutex<Option<Mapper>>,
    permissions: Mutex<BTreeMap<RequestId, PendingPermission>>,
    /// The turn running now, so an interrupt can wait for its end.
    active: watch::Sender<Option<TurnId>>,
    process: Mutex<Option<OwnedProcess>>,
    /// Whether a reader task owns the end of the event channel.
    reading: AtomicBool,
    /// Set by `close`, so the turn it ends is interrupted, not failed.
    closing: AtomicBool,
    exit_stderr: Mutex<String>,
    /// The skills, as text, until the first prompt of a new session carries
    /// them.
    intro: FirstPromptIntro,
    events: Mutex<Option<mpsc::Sender<HarnessEvent>>>,
    stopped: watch::Sender<bool>,
}

/// A session with one agent process. Dropping it kills the process group,
/// closed or not.
pub struct AcpSession {
    inner: Arc<Inner>,
}

impl Drop for AcpSession {
    fn drop(&mut self) {
        drop(lock(&self.inner.process).take());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn failed(error: &CallError) -> HarnessError {
    match error {
        CallError::Rpc(e) if e.code == AUTH_REQUIRED => HarnessError::SignInRequired,
        CallError::Rpc(e) => HarnessError::Failed(format!("the agent refused: {}", e.message)),
        CallError::Closed => HarnessError::SessionStopped,
    }
}

impl AcpSession {
    pub fn open(launch: Launch) -> Session {
        let (tx, events) = mpsc::channel(SESSION_EVENT_BUFFER);
        let _ = tx.try_send(HarnessEvent::Status(SessionStatus::Starting));
        let inner = Arc::new(Inner {
            evidence: Mutex::default(),
            launch,
            transport: Mutex::new(None),
            hosted: Mutex::new(None),
            mapper: Mutex::new(None),
            permissions: Mutex::new(BTreeMap::new()),
            active: watch::channel(None).0,
            process: Mutex::new(None),
            reading: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            exit_stderr: Mutex::new(String::new()),
            intro: FirstPromptIntro::default(),
            events: Mutex::new(Some(tx)),
            stopped: watch::channel(false).0,
        });
        Session {
            runtime: Box::new(Self { inner }),
            events,
        }
    }
}

impl Inner {
    fn transport(&self) -> Result<Arc<Transport>, HarnessError> {
        lock(&self.transport)
            .clone()
            .ok_or(HarnessError::SessionStopped)
    }

    fn map<T: Default>(&self, f: impl FnOnce(&mut Mapper) -> T) -> T {
        lock(&self.mapper).as_mut().map(f).unwrap_or_default()
    }

    async fn emit(&self, event: HarnessEvent) {
        let tx = lock(&self.events).clone();
        if let Some(tx) = tx {
            let evidence = lock(&self.evidence).observe(&event);
            if let Some(observation) = evidence {
                let _ = tx.send(observation).await;
            }
            let _ = tx.send(event).await;
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, HarnessError> {
        self.transport()?
            .call(method, params)
            .await
            .map_err(|e| failed(&e))
    }

    /// Settles the open turn, if any, and tells the engine.
    async fn end_turn(
        &self,
        outcome: TurnOutcome,
        disposition: ThreadDisposition,
        usage: Option<&wire::PromptUsage>,
    ) {
        let turn = self.map(|m| m.active());
        let events = self.map(|m| m.end(outcome, disposition, usage));
        lock(&self.permissions).clear();
        // Cleared before the end is reported, so the next turn, which the
        // engine may start once it sees the end, finds `active` its own.
        // Only this turn's mark is cleared.
        self.active.send_if_modified(|active| {
            let ours = turn.is_some() && *active == turn;
            if ours {
                *active = None;
            }
            ours
        });
        for event in events {
            self.emit(event).await;
        }
    }

    async fn shut_down(&self, grace: Duration) {
        let transport = lock(&self.transport).clone();
        if let Some(transport) = transport {
            transport.close().await;
        }
        let process = lock(&self.process).take();
        if let Some(process) = process {
            process.terminate(grace).await;
        }
    }

    fn exit_reason(&self) -> String {
        let stderr = lock(&self.exit_stderr).clone();
        let stderr = stderr.trim();
        if stderr.is_empty() {
            "the agent process exited".to_owned()
        } else {
            format!("the agent process exited: {stderr}")
        }
    }

    /// What the agent writes: updates become events, a permission request
    /// becomes a botd request, and any other request is declined.
    async fn on_inbound(&self, transport: &Transport, inbound: Inbound) {
        match inbound {
            Inbound::Notification { method, params } if method == "session/update" => {
                let Ok(note) = serde_json::from_value::<SessionNotification>(params) else {
                    return;
                };
                let ours = lock(&self.hosted)
                    .as_ref()
                    .is_none_or(|h| h.native == note.session_id);
                if !ours {
                    return;
                }
                if let Update::CurrentModeUpdate { current_mode_id } = &note.update
                    && let Some(h) = lock(&self.hosted).as_mut()
                {
                    h.mode = self.launch.agent.mode_named(current_mode_id);
                }
                for event in self.map(|m| m.on_update(note.update)) {
                    self.emit(event).await;
                }
            }
            Inbound::Request { id, method, params } if method == "session/request_permission" => {
                self.on_permission(transport, id, params).await;
            }
            other => decline(transport, other).await,
        }
    }

    async fn on_permission(&self, transport: &Transport, id: Value, params: Value) {
        let thread = lock(&self.hosted).as_ref().map(|h| h.thread);
        let turn = self.map(|m| m.active());
        let parsed = serde_json::from_value::<PermissionRequest>(params).ok();
        let (Some(thread), Some(turn), Some(request)) = (thread, turn, parsed) else {
            // Nothing is waiting on an answer botd could give.
            let _ = transport.respond(&id, wire::permission_outcome(None)).await;
            return;
        };
        let native = id.to_string();
        let request_id = ids::request(thread, turn, &native);
        let call = &request.tool_call;
        let action = match call.kind.as_deref() {
            Some("execute") => ApprovalAction::Command,
            Some("edit" | "delete" | "move") => ApprovalAction::FileChange,
            Some("read") => ApprovalAction::FileRead,
            Some(_) | None => ApprovalAction::Tool,
        };
        let details = RequestDetails::Approval {
            action,
            summary: call.title.clone().unwrap_or_default(),
            options: request
                .options
                .iter()
                .map(|o| RequestOption {
                    id: o.option_id.clone(),
                    label: o.name.clone(),
                    description: o.kind.clone(),
                })
                .collect(),
        };
        lock(&self.permissions).insert(
            request_id,
            PendingPermission {
                rpc_id: id,
                options: request.options.into_iter().map(|o| o.option_id).collect(),
            },
        );
        self.emit(HarnessEvent::RequestOpened {
            thread,
            turn,
            request: request_id,
            details,
        })
        .await;
        self.emit(HarnessEvent::Status(SessionStatus::Waiting))
            .await;
    }
}

/// Reads the agent's output until it ends, then reports the open turn
/// ended, kills what is left of the process group and closes the event
/// channel.
async fn read(inner: Arc<Inner>, transport: Arc<Transport>, stdout: tokio::process::ChildStdout) {
    let mut reader = Reader::new(stdout);
    while let Some(inbound) = reader.next(&transport).await {
        inner.on_inbound(&transport, inbound).await;
    }
    // The pipe closed: wait for the process to exit so its stderr is whole.
    let process = lock(&inner.process).take();
    if let Some(mut process) = process {
        let _ = tokio::time::timeout(STDERR_DRAIN, process.child_mut().wait()).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        *lock(&inner.exit_stderr) = process.stderr();
        *lock(&inner.process) = Some(process);
    }
    let outcome = if inner.closing.load(Ordering::SeqCst) {
        TurnOutcome::Interrupted
    } else {
        TurnOutcome::Failed {
            message: inner.exit_reason(),
        }
    };
    inner
        .end_turn(outcome, ThreadDisposition::Broken, None)
        .await;
    inner
        .emit(HarnessEvent::Status(SessionStatus::Stopped))
        .await;
    inner.shut_down(Duration::ZERO).await;
    lock(&inner.events).take();
    inner.stopped.send_replace(true);
}

impl AcpSession {
    /// The environment variable that limits the agent to `tools`, if any.
    fn tool_env(&self, tools: &Tools) -> Result<Vec<(OsString, OsString)>, HarnessError> {
        if tools.is_all() {
            return Ok(Vec::new());
        }
        let agent = self.inner.launch.agent;
        let Some(limit) = &agent.tools else {
            return Err(HarnessError::Failed(format!(
                "botd cannot limit {} to some kinds of tool, and does not pretend to. Run this thread where `tools` lists every kind",
                if agent.is_known() {
                    agent.name
                } else {
                    "this ACP agent"
                },
            )));
        };
        let mut names: Vec<&str> = tools.iter().flat_map(limit.names).copied().collect();
        if names.is_empty() {
            names.push(limit.nothing);
        }
        Ok(vec![(
            limit.variable.into(),
            serde_json::json!(names).to_string().into(),
        )])
    }

    /// Fails when a file of the agent's own would give the thread tools the
    /// limit leaves out. The environment's allowlist is the lowest layer that
    /// can be overruled, and botd does not emulate a limit the agent does not
    /// keep.
    fn refuse_overridden_tools(&self, tools: &Tools) -> Result<(), HarnessError> {
        if tools.is_all() {
            return Ok(());
        }
        let launch = &self.inner.launch;
        let Some(files) = Files::of(launch.agent, &launch.spawn.env) else {
            return Ok(());
        };
        let overriding = files.tool_overrides(&launch.cwd);
        if overriding.is_empty() {
            return Ok(());
        }
        let list: Vec<String> = overriding.iter().map(|p| p.display().to_string()).collect();
        Err(HarnessError::Failed(format!(
            "{} would ignore botd's tool limit: {} sets which tools it has, and its own files outrank the limit botd passes. Remove that setting, or run this thread where `tools` lists every kind",
            launch.agent.name,
            list.join(", ")
        )))
    }

    /// Starts the process for `request` and opens the conversation.
    async fn start(&self, request: &EnsureThread) -> Result<NativeThreadRef, HarnessError> {
        let inner = &self.inner;
        let agent = inner.launch.agent;
        let extra = self.tool_env(&request.tools)?;
        self.refuse_overridden_tools(&request.tools)?;
        let started = inner
            .launch
            .spawn
            .start(
                &inner.launch.cwd,
                Some(request.thread),
                Stderr::Kept,
                &extra,
            )
            .await
            .map_err(HarnessError::Failed)?;
        let transport = Arc::clone(&started.transport);
        *lock(&inner.transport) = Some(Arc::clone(&transport));
        *lock(&inner.mapper) = Some(Mapper::new(request.thread));
        *lock(&inner.process) = Some(started.process);
        inner.reading.store(true, Ordering::SeqCst);
        tokio::spawn(read(Arc::clone(inner), transport, started.stdout));

        let init = match inner.call("initialize", wire::initialize_params()).await {
            Err(HarnessError::SessionStopped) => {
                // The reader records stderr before it closes the channel.
                let mut stopped = inner.stopped.subscribe();
                let _ = stopped.wait_for(|s| *s).await;
                return Err(HarnessError::Failed(inner.exit_reason()));
            }
            other => other?,
        };
        let init: Initialized = serde_json::from_value(init).unwrap_or_default();
        if init.protocol_version != wire::PROTOCOL_VERSION {
            inner.shut_down(Duration::ZERO).await;
            return Err(HarnessError::Failed(format!(
                "{} speaks ACP version {}, botd speaks {}",
                agent.name,
                init.protocol_version,
                wire::PROTOCOL_VERSION
            )));
        }
        let cwd = &inner.launch.cwd;
        let servers = match &inner.launch.tools {
            None => Vec::new(),
            Some(endpoint) if init.agent_capabilities.mcp_capabilities.http => {
                vec![wire::tool_server(&endpoint.url, &endpoint.token)]
            }
            Some(_) => {
                inner.shut_down(Duration::ZERO).await;
                return Err(HarnessError::Failed(format!(
                    "{} cannot reach an HTTP MCP server, so it cannot use botd's tools for this thread",
                    agent.name
                )));
            }
        };
        let (native, opened) = if let Some(NativeThreadRef(native)) = &request.resume {
            let has = &init.agent_capabilities;
            let method = if has.session_capabilities.resume.is_some() {
                "session/resume"
            } else if has.load_session {
                "session/load"
            } else {
                inner.shut_down(Duration::ZERO).await;
                return Err(HarnessError::Failed(format!(
                    "{} cannot load a session, so it cannot resume this thread in a new process",
                    agent.name
                )));
            };
            let answer = self
                .open_or_stop(method, wire::existing_session(native, cwd, &servers))
                .await?;
            (native.clone(), answer)
        } else {
            let answer = self
                .open_or_stop("session/new", wire::new_session(cwd, &servers))
                .await?;
            let native = answer.session_id.clone().ok_or_else(|| {
                HarnessError::Failed("the agent opened a session with no id".to_owned())
            })?;
            inner.intro.set(&inner.launch.skills);
            (native, answer)
        };
        let mode = opened
            .modes
            .as_ref()
            .and_then(|m| agent.mode_named(&m.current_mode_id));
        *lock(&inner.hosted) = Some(Hosted {
            thread: request.thread,
            native: native.clone(),
            opened,
            mode,
        });
        self.set_mode(request.permission_mode).await?;
        self.set_model(&request.model).await?;
        inner.emit(HarnessEvent::Status(SessionStatus::Ready)).await;
        Ok(NativeThreadRef(native))
    }

    /// Opens or loads a session, ending the process when that fails.
    async fn open_or_stop(&self, method: &str, params: Value) -> Result<Opened, HarnessError> {
        match self.inner.call(method, params).await {
            Ok(value) => Ok(serde_json::from_value(value).unwrap_or_default()),
            Err(e) => {
                self.inner.shut_down(Duration::ZERO).await;
                Err(e)
            }
        }
    }

    fn hosts(&self, thread: ThreadId) -> Result<(), HarnessError> {
        match &*lock(&self.inner.hosted) {
            Some(h) if h.thread == thread => Ok(()),
            Some(_) => Err(HarnessError::Failed(
                "this agent process hosts another thread".to_owned(),
            )),
            None => Err(HarnessError::Failed("no thread is open".to_owned())),
        }
    }

    fn native(&self) -> Result<String, HarnessError> {
        lock(&self.inner.hosted)
            .as_ref()
            .map(|h| h.native.clone())
            .ok_or(HarnessError::SessionStopped)
    }

    /// Puts the agent in the mode that stands for `mode`.
    async fn set_mode(&self, mode: PermissionMode) -> Result<(), HarnessError> {
        let agent = self.inner.launch.agent;
        let (native, now, offered) = {
            let hosted = lock(&self.inner.hosted);
            let h = hosted.as_ref().ok_or(HarnessError::SessionStopped)?;
            let offered: Vec<String> = h.opened.mode_ids().into_iter().map(str::to_owned).collect();
            (h.native.clone(), h.mode, offered)
        };
        if agent.modes.is_empty() {
            // An agent with no modes asks and has no other behaviour.
            return if mode == PermissionMode::ApprovalRequired && offered.is_empty() {
                Ok(())
            } else {
                Err(HarnessError::Failed(format!(
                    "this ACP agent has no way to run in the {mode:?} permission mode"
                )))
            };
        }
        if now == Some(mode) {
            return Ok(());
        }
        let id = agent
            .mode_id(mode)
            .filter(|id| offered.iter().any(|o| o == id))
            .ok_or_else(|| {
                HarnessError::Failed(format!("{} does not offer the {mode:?} mode", agent.name))
            })?;
        self.inner
            .call("session/set_mode", wire::set_mode(&native, id))
            .await?;
        if let Some(h) = lock(&self.inner.hosted).as_mut() {
            h.mode = Some(mode);
        }
        Ok(())
    }

    /// Switches the agent to `model` and its thinking level. The options
    /// are the agent's own config options: the one labelled `model`, and the
    /// one labelled `thought_level` for botd's `thinking` model option.
    async fn set_model(&self, model: &ModelSelection) -> Result<(), HarnessError> {
        let agent = self.inner.launch.agent;
        let thinking = model.options.get("thinking");
        if let Some(key) = model.options.keys().find(|k| *k != "thinking") {
            return Err(HarnessError::Failed(format!(
                "{} has no model option {key}",
                agent.name
            )));
        }
        let name = model.model.0.trim();
        if !name.is_empty() && name != "default" {
            self.set_option("model", Some(agent.model_option), name)
                .await?;
        }
        if let Some(level) = thinking {
            self.set_option("thought_level", agent.thinking_option, level)
                .await?;
        }
        Ok(())
    }

    async fn set_option(
        &self,
        category: &str,
        fallback: Option<&str>,
        value: &str,
    ) -> Result<(), HarnessError> {
        let (native, id, now) = {
            let hosted = lock(&self.inner.hosted);
            let h = hosted.as_ref().ok_or(HarnessError::SessionStopped)?;
            let option = h.opened.option(category, fallback).ok_or_else(|| {
                HarnessError::Failed(format!(
                    "{} offers no {category} option",
                    self.inner.launch.agent.name
                ))
            })?;
            let now = option
                .current_value
                .as_ref()
                .and_then(Value::as_str)
                .map(str::to_owned);
            (h.native.clone(), option.id.clone(), now)
        };
        if now.as_deref() == Some(value) {
            return Ok(());
        }
        let answer = self
            .inner
            .call(
                "session/set_config_option",
                wire::set_config_option(&native, &id, value),
            )
            .await?;
        // The answer lists every option again, as a model changes the
        // levels the next one offers.
        let refreshed: Opened = serde_json::from_value(answer).unwrap_or_default();
        if !refreshed.config_options.is_empty()
            && let Some(h) = lock(&self.inner.hosted).as_mut()
        {
            h.opened.config_options = refreshed.config_options;
        }
        Ok(())
    }
}

impl HarnessSession for AcpSession {
    fn ensure_thread(
        &self,
        request: EnsureThread,
    ) -> BoxFuture<'_, Result<NativeThreadRef, HarnessError>> {
        Box::pin(async move {
            if let Some(h) = &*lock(&self.inner.hosted) {
                return if h.thread == request.thread {
                    Ok(NativeThreadRef(h.native.clone()))
                } else {
                    Err(HarnessError::Failed(
                        "this agent process hosts another thread".to_owned(),
                    ))
                };
            }
            if self.inner.reading.load(Ordering::SeqCst) {
                return Err(HarnessError::Failed(
                    "an earlier start of this session did not finish".to_owned(),
                ));
            }
            self.start(&request).await
        })
    }

    fn start_turn(&self, input: TurnInput) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            self.hosts(input.thread)?;
            if !input.message.attachments.is_empty() {
                return Err(HarnessError::Failed(
                    "the ACP adapter does not send attachments yet".to_owned(),
                ));
            }
            self.set_mode(input.permission_mode).await?;
            self.set_model(&input.model).await?;
            let native = self.native()?;
            let transport = self.inner.transport()?;
            let intro = self.inner.intro.pending();
            let started = self.inner.map(|m| Some(m.begin(input.turn)));
            self.inner.active.send_replace(Some(input.turn));
            if let Some(event) = started {
                self.inner.emit(event).await;
            }
            self.inner
                .emit(HarnessEvent::Status(SessionStatus::Running))
                .await;
            let pending = match transport
                .send(
                    "session/prompt",
                    wire::prompt(&native, intro.as_deref(), &input.message.text),
                )
                .await
            {
                Ok(pending) => pending,
                Err(e) => {
                    self.inner.map(Mapper::abandon);
                    self.inner.active.send_replace(None);
                    return Err(failed(&e));
                }
            };
            // The agent has the prompt, and the intro with it.
            self.inner.intro.sent();
            let inner = Arc::clone(&self.inner);
            tokio::spawn(async move {
                let (outcome, usage) = match pending.answer().await {
                    Ok(value) => match serde_json::from_value::<PromptResult>(value) {
                        Ok(result) => (stop_outcome(&result.stop_reason), result.usage),
                        Err(e) => (
                            TurnOutcome::Failed {
                                message: format!("unreadable prompt answer: {e}"),
                            },
                            None,
                        ),
                    },
                    Err(CallError::Rpc(e)) => (
                        TurnOutcome::Failed {
                            message: if e.code == AUTH_REQUIRED {
                                format!("the agent is not signed in: {}", e.message)
                            } else {
                                e.message
                            },
                        },
                        None,
                    ),
                    // The agent is gone. The reader reports the turn ended.
                    Err(CallError::Closed) => return,
                };
                inner
                    .end_turn(outcome, ThreadDisposition::Reusable, usage.as_ref())
                    .await;
                inner.emit(HarnessEvent::Status(SessionStatus::Ready)).await;
            });
            Ok(())
        })
    }

    fn steer(&self, _input: SteerInput) -> BoxFuture<'_, Result<(), HarnessError>> {
        // ACP has no way to add to a running prompt.
        Box::pin(async { Err(HarnessError::SteerDeclined) })
    }

    fn interrupt(
        &self,
        _thread: ThreadId,
        turn: TurnId,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let mut active = self.inner.active.subscribe();
            if *active.borrow() != Some(turn) {
                return Ok(());
            }
            let native = self.native()?;
            let transport = self.inner.transport()?;
            // An agent must be told its pending requests are cancelled.
            let pending = std::mem::take(&mut *lock(&self.inner.permissions));
            for request in pending.values() {
                let _ = transport
                    .respond(&request.rpc_id, wire::permission_outcome(None))
                    .await;
            }
            let work = async {
                loop {
                    transport
                        .notify("session/cancel", serde_json::json!({"sessionId": native}))
                        .await
                        .map_err(|e| failed(&e))?;
                    tokio::select! {
                        ended = active.wait_for(|a| *a != Some(turn)) => {
                            return ended.map(|_| ()).map_err(|_| HarnessError::SessionStopped);
                        }
                        () = tokio::time::sleep(CANCEL_AGAIN) => {}
                    }
                }
            };
            tokio::time::timeout(timeout, work)
                .await
                .unwrap_or(Err(HarnessError::InterruptTimeout))
        })
    }

    fn answer(
        &self,
        thread: ThreadId,
        request: RequestId,
        answer: RequestAnswer,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            self.hosts(thread)?;
            let RequestAnswer::Choose { option } = answer else {
                return Err(HarnessError::Failed(
                    "an ACP permission request takes one option".to_owned(),
                ));
            };
            let transport = self.inner.transport()?;
            let pending = {
                let mut open = lock(&self.inner.permissions);
                match open.get(&request) {
                    Some(p) if p.options.contains(&option) => open.remove(&request),
                    Some(_) => {
                        return Err(HarnessError::Failed(
                            "that is not one of the agent's options".to_owned(),
                        ));
                    }
                    None => None,
                }
            };
            let Some(pending) = pending else {
                return Err(HarnessError::Failed(
                    "the agent has no such open request".to_owned(),
                ));
            };
            transport
                .respond(&pending.rpc_id, wire::permission_outcome(Some(&option)))
                .await
                .map_err(|e| failed(&e))?;
            self.inner
                .emit(HarnessEvent::Status(SessionStatus::Running))
                .await;
            Ok(())
        })
    }

    fn apply_model(
        &self,
        thread: ThreadId,
        model: ModelSelection,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            self.hosts(thread)?;
            self.set_model(&model).await
        })
    }

    fn rollback(
        &self,
        _thread: ThreadId,
        _target: RollbackTarget,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async { Err(HarnessError::Unsupported) })
    }

    fn fork(&self, _request: ForkThread) -> BoxFuture<'_, Result<NativeThreadRef, HarnessError>> {
        Box::pin(async { Err(HarnessError::Unsupported) })
    }

    fn compact(&self, _thread: ThreadId) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async { Err(HarnessError::Unsupported) })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            self.inner.closing.store(true, Ordering::SeqCst);
            if lock(&self.inner.transport).is_none() {
                // Never started: no reader will close the channel.
                lock(&self.inner.events).take();
                return;
            }
            self.inner.shut_down(CLOSE_GRACE).await;
            let mut stopped = self.inner.stopped.subscribe();
            let _ = stopped.wait_for(|s| *s).await;
        })
    }
}

fn stop_outcome(reason: &str) -> TurnOutcome {
    match reason {
        "end_turn" => TurnOutcome::Completed,
        "cancelled" => TurnOutcome::Interrupted,
        "max_tokens" => failure("the model reached its token limit"),
        "max_turn_requests" => {
            failure("the agent reached its limit of model requests for one turn")
        }
        "refusal" => failure("the agent refused to continue"),
        other => failure(&format!(
            "the agent stopped with an unknown reason: {other}"
        )),
    }
}

fn failure(message: &str) -> TurnOutcome {
    TurnOutcome::Failed {
        message: message.to_owned(),
    }
}
