//! One `claude` process hosting one thread.
//!
//! The process starts in [`ensure_thread`](HarnessSession::ensure_thread),
//! not when the session opens: resume, session id, model and permission
//! mode are flags of the command line. The session then speaks the CLI's
//! stream-json protocol on its pipes, and a reader task maps every line the
//! CLI writes through the [`Mapper`].

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_harness::domain::{
    ModelSelection, NativeThreadRef, PermissionMode, RequestAnswer, RequestId, ThreadId, TurnId,
};
use botd_harness::{
    BoxFuture, EnsureThread, ForkThread, HarnessError, HarnessEvent, HarnessSession, OwnedProcess,
    ProcessLedger, ProgramSpec, RollbackTarget, SESSION_EVENT_BUFFER, Session, SessionStatus,
    Skill, Stderr, SteerInput, ToolEndpoint, TurnInput,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot, watch};

use crate::cli::{self, Conversation, Version};
use crate::skills;
use crate::turn::{Mapper, Step, TurnSignal};
use crate::wire::{self, Initialized, Line};

/// How long a closing session lets the CLI exit on its own once its stdin
/// is closed. The CLI exits on end of input.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// How long the reader waits for an exited process's stderr to drain.
const STDERR_DRAIN: Duration = Duration::from_millis(200);

/// What a session needs to start its process.
pub struct Launch {
    pub program: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub ledger: Arc<ProcessLedger>,
    pub cwd: PathBuf,
    /// Whether the CLI may bypass permissions, which it refuses as root.
    pub bypass: bool,
    /// Whether the user trusts the project, so the CLI may load its
    /// settings files, their hooks and its `.mcp.json` servers.
    pub trusted: bool,
    /// The botd tool endpoint the thread may call, when it has one.
    pub tools: Option<ToolEndpoint>,
    /// The skills botd hands the agent, as a plugin the CLI loads.
    pub skills: Vec<Skill>,
}

impl Launch {
    /// The environment of the CLI process: the profile's, and the thread's
    /// token for the tool endpoint.
    fn child_env(&self) -> Vec<(OsString, OsString)> {
        let mut env = self.env.clone();
        if let Some(tools) = &self.tools {
            env.push((cli::TOOL_TOKEN_ENV.into(), tools.token.clone().into()));
        }
        env
    }

    /// The flags that give the CLI the tool endpoint.
    fn endpoint_args(&self) -> Vec<OsString> {
        self.tools
            .as_ref()
            .map_or_else(Vec::new, |tools| cli::endpoint_args(&tools.url))
    }
}

/// The thread the process hosts and the settings it runs with now.
struct Hosted {
    thread: ThreadId,
    model: ModelSelection,
    /// `None` after the CLI switched to a mode botd has no name for.
    mode: Option<PermissionMode>,
    /// The names and aliases of the CLI's own slash commands.
    commands: Vec<String>,
}

/// Why a session cannot run in full access, when it cannot.
fn no_bypass(launch: &Launch, mode: PermissionMode) -> Result<(), HarnessError> {
    if mode == PermissionMode::FullAccess && !launch.bypass {
        return Err(HarnessError::Failed(
            "Claude Code refuses to bypass permission checks when it runs as root, so botd has no full access for it here".to_owned(),
        ));
    }
    Ok(())
}

fn effort_of(model: &ModelSelection) -> Result<Option<&str>, HarnessError> {
    cli::effort(model).map_err(HarnessError::Failed)
}

type AckSender = oneshot::Sender<Result<Value, String>>;

struct Inner {
    evidence: Mutex<botd_harness::ApprovalEvidence>,
    launch: Launch,
    hosted: Mutex<Option<Hosted>>,
    mapper: Mutex<Option<Mapper>>,
    signal: watch::Sender<TurnSignal>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    acks: Mutex<BTreeMap<String, AckSender>>,
    next_id: AtomicU64,
    process: Mutex<Option<OwnedProcess>>,
    /// The folder of botd's skills the process loaded, removed with the
    /// session.
    plugin: Mutex<Option<skills::PluginFolder>>,
    /// Whether a reader task owns the end of the event channel.
    reading: AtomicBool,
    /// What the process wrote to stderr before it exited.
    exit_stderr: Mutex<String>,
    events: Mutex<Option<mpsc::Sender<HarnessEvent>>>,
    /// Set once the process is gone and the event channel closed.
    stopped: watch::Sender<bool>,
}

/// A session with one `claude` process. Dropping it kills the process
/// group, closed or not.
pub struct ClaudeSession {
    inner: Arc<Inner>,
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        drop(lock(&self.inner.process).take());
        drop(lock(&self.inner.plugin).take());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ClaudeSession {
    pub fn open(launch: Launch) -> Session {
        let (tx, events) = mpsc::channel(SESSION_EVENT_BUFFER);
        let _ = tx.try_send(HarnessEvent::Status(SessionStatus::Starting));
        let inner = Arc::new(Inner {
            evidence: Mutex::default(),
            launch,
            hosted: Mutex::new(None),
            mapper: Mutex::new(None),
            signal: watch::channel(TurnSignal::default()).0,
            stdin: tokio::sync::Mutex::new(None),
            acks: Mutex::new(BTreeMap::new()),
            next_id: AtomicU64::new(1),
            process: Mutex::new(None),
            plugin: Mutex::new(None),
            reading: AtomicBool::new(false),
            exit_stderr: Mutex::new(String::new()),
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
    /// Runs `f` on the mapper and publishes the turn signal it leaves.
    fn map<T: Default>(&self, f: impl FnOnce(&mut Mapper) -> T) -> T {
        let mut mapper = lock(&self.mapper);
        let Some(mapper) = mapper.as_mut() else {
            return T::default();
        };
        let out = f(mapper);
        self.signal.send_replace(mapper.signal());
        out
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

    async fn write(&self, value: &Value) -> Result<(), HarnessError> {
        let mut line = value.to_string();
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        let pipe = stdin.as_mut().ok_or(HarnessError::SessionStopped)?;
        if pipe.write_all(line.as_bytes()).await.is_err() || pipe.flush().await.is_err() {
            return Err(HarnessError::SessionStopped);
        }
        Ok(())
    }

    /// Sends a control request and waits for the CLI's answer.
    async fn call(&self, request: &Value) -> Result<Value, HarnessError> {
        let id = format!("botd-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        lock(&self.acks).insert(id.clone(), tx);
        if let Err(e) = self.write(&wire::control_request(&id, request)).await {
            lock(&self.acks).remove(&id);
            return Err(e);
        }
        match rx.await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(error)) => Err(HarnessError::Failed(format!(
                "Claude Code refused: {error}"
            ))),
            Err(_) => Err(HarnessError::SessionStopped),
        }
    }

    /// Closes stdin, lets the process exit for `grace`, then kills its group.
    async fn shut_down(&self, grace: Duration) {
        self.stdin.lock().await.take();
        let process = lock(&self.process).take();
        if let Some(process) = process {
            process.terminate(grace).await;
        }
        drop(lock(&self.plugin).take());
    }

    /// Why the process exited, for a call that needed it alive.
    fn exit_reason(&self) -> HarnessError {
        let stderr = lock(&self.exit_stderr).clone();
        let stderr = stderr.trim();
        HarnessError::Failed(if stderr.is_empty() {
            "the claude process exited".to_owned()
        } else {
            format!("the claude process exited: {stderr}")
        })
    }
}

/// Reads the CLI's output until it ends, then reports the open turn ended,
/// kills what is left of the process group and closes the event channel.
async fn read(inner: Arc<Inner>, stdout: ChildStdout) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(text)) = lines.next_line().await {
        // A line that is not JSON at all is not the protocol's.
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let line = match serde_json::from_value::<Line>(value) {
            Ok(line) => line,
            Err(e) => {
                eprintln!("claude session: unreadable line ({e}): {text}");
                continue;
            }
        };
        for step in inner.map(|m| m.on_line(line)) {
            match step {
                Step::Emit(event) => inner.emit(event).await,
                Step::Ack { request_id, result } => {
                    if let Some(tx) = lock(&inner.acks).remove(&request_id) {
                        let _ = tx.send(result);
                    }
                }
                Step::Reply(value) => {
                    let _ = inner.write(&value).await;
                }
            }
        }
    }
    // The pipe closed: wait for the process to exit so its stderr is whole.
    let process = lock(&inner.process).take();
    if let Some(mut process) = process {
        let _ = tokio::time::timeout(STDERR_DRAIN, process.child_mut().wait()).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        *lock(&inner.exit_stderr) = process.stderr();
        *lock(&inner.process) = Some(process);
    }
    let stderr = lock(&inner.exit_stderr).clone();
    for event in inner.map(|m| m.on_exit(&stderr)) {
        inner.emit(event).await;
    }
    inner
        .emit(HarnessEvent::Status(SessionStatus::Stopped))
        .await;
    lock(&inner.acks).clear();
    inner.shut_down(Duration::ZERO).await;
    lock(&inner.events).take();
    inner.stopped.send_replace(true);
}

impl ClaudeSession {
    /// Starts the process for `request` and completes the handshake.
    async fn start(&self, request: &EnsureThread) -> Result<NativeThreadRef, HarnessError> {
        let inner = &self.inner;
        let conversation = match &request.resume {
            Some(native) => Conversation::Resume {
                session_id: native.0.clone(),
            },
            None => Conversation::New {
                session_id: uuid::Uuid::new_v4().to_string(),
            },
        };
        let (Conversation::New { session_id } | Conversation::Resume { session_id }) =
            &conversation;
        let native = NativeThreadRef(session_id.clone());
        let effort = effort_of(&request.model)?;
        no_bypass(&inner.launch, request.permission_mode)?;
        let folder = skills::write(&inner.launch.ledger, &inner.launch.skills)
            .map_err(|e| HarnessError::Failed(format!("writing botd's skills: {e}")))?;
        let plugin = folder
            .as_ref()
            .map(|folder| skills::plugin_args(folder.path()))
            .unwrap_or_default();
        // Kept from here, so it goes with the session however it ends.
        *lock(&inner.plugin) = folder;
        let mut process = inner
            .launch
            .ledger
            .spawn(ProgramSpec {
                program: inner.launch.program.clone(),
                args: cli::session_args(
                    &conversation,
                    &request.model,
                    effort,
                    request.permission_mode,
                    &request.tools,
                    inner.launch.bypass,
                    inner.launch.trusted,
                )
                .into_iter()
                .chain(inner.launch.endpoint_args())
                .chain(plugin)
                .collect(),
                cwd: inner.launch.cwd.clone(),
                env: inner.launch.child_env(),
                stderr: Stderr::Kept,
                thread: Some(request.thread),
            })
            .await
            .map_err(|e| HarnessError::Failed(format!("claude did not start: {e}")))?;
        let stdin = process.child_mut().stdin.take();
        let stdout = process.child_mut().stdout.take();
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            return Err(HarnessError::Failed("claude has no pipes".to_owned()));
        };
        *lock(&inner.mapper) = Some(Mapper::new(request.thread, native.0.clone()));
        *inner.stdin.lock().await = Some(stdin);
        *lock(&inner.process) = Some(process);
        inner.reading.store(true, Ordering::SeqCst);
        tokio::spawn(read(Arc::clone(inner), stdout));

        let answer = match inner.call(&json!({"subtype": "initialize"})).await {
            Err(HarnessError::SessionStopped) => {
                // The reader records stderr before it closes the channel.
                let mut stopped = inner.stopped.subscribe();
                let _ = stopped.wait_for(|s| *s).await;
                return Err(inner.exit_reason());
            }
            other => other?,
        };
        let initialized: Initialized = serde_json::from_value(answer).unwrap_or_default();
        let version = initialized.claude_code_version.unwrap_or_default();
        if !Version::parse(&version).is_some_and(Version::supported) {
            inner.shut_down(Duration::ZERO).await;
            return Err(HarnessError::Failed(cli::unsupported(&version)));
        }
        if initialized.account.signed_out() {
            inner.shut_down(Duration::ZERO).await;
            return Err(HarnessError::SignInRequired);
        }
        inner.emit(HarnessEvent::Status(SessionStatus::Ready)).await;
        *lock(&inner.hosted) = Some(Hosted {
            thread: request.thread,
            model: request.model.clone(),
            mode: Some(request.permission_mode),
            commands: initialized
                .commands
                .into_iter()
                .flat_map(|c| std::iter::once(c.name).chain(c.aliases))
                .collect(),
        });
        Ok(native)
    }

    /// Checks `thread` is the one the process hosts.
    fn hosts(&self, thread: ThreadId) -> Result<(), HarnessError> {
        match &*lock(&self.inner.hosted) {
            Some(h) if h.thread == thread => Ok(()),
            Some(_) => Err(HarnessError::Failed(
                "this claude process hosts another thread".to_owned(),
            )),
            None => Err(HarnessError::Failed("no thread is open".to_owned())),
        }
    }

    /// Switches the running process to `model`: its model with
    /// `set_model`, its effort through the CLI's flag settings.
    async fn set_model(&self, model: &ModelSelection) -> Result<(), HarnessError> {
        let effort = effort_of(model)?;
        let Some(now) = lock(&self.inner.hosted).as_ref().map(|h| h.model.clone()) else {
            return Err(HarnessError::SessionStopped);
        };
        if now.model != model.model {
            let name = cli::model(model).unwrap_or("default");
            self.inner
                .call(&json!({"subtype": "set_model", "model": name}))
                .await?;
        }
        if cli::effort(&now).ok().flatten() != effort {
            self.inner
                .call(
                    &json!({"subtype": "apply_flag_settings", "settings": {"effortLevel": effort}}),
                )
                .await?;
        }
        if let Some(h) = lock(&self.inner.hosted).as_mut() {
            h.model = model.clone();
        }
        Ok(())
    }

    async fn set_mode(&self, mode: PermissionMode) -> Result<(), HarnessError> {
        no_bypass(&self.inner.launch, mode)?;
        self.inner
            .call(&json!({"subtype": "set_permission_mode", "mode": cli::permission_mode(mode)}))
            .await?;
        if let Some(h) = lock(&self.inner.hosted).as_mut() {
            h.mode = Some(mode);
        }
        Ok(())
    }
}

impl HarnessSession for ClaudeSession {
    fn ensure_thread(
        &self,
        request: EnsureThread,
    ) -> BoxFuture<'_, Result<NativeThreadRef, HarnessError>> {
        Box::pin(async move {
            if let Some(h) = &*lock(&self.inner.hosted) {
                return if h.thread == request.thread {
                    // A `/clear` moves the process to a new conversation,
                    // which the engine records from this answer.
                    let native = lock(&self.inner.mapper)
                        .as_ref()
                        .map(|m| m.native().to_owned())
                        .ok_or(HarnessError::SessionStopped)?;
                    Ok(NativeThreadRef(native))
                } else {
                    Err(HarnessError::Failed(
                        "this claude process hosts another thread".to_owned(),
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
                    "the Claude adapter does not send attachments yet".to_owned(),
                ));
            }
            let (model, mode) = {
                let hosted = lock(&self.inner.hosted);
                let h = hosted.as_ref().ok_or(HarnessError::SessionStopped)?;
                // A slash command would bypass the engine: `/clear`, `/model`
                // and `/compact` change the conversation and its settings
                // behind its back, and `/loop` starts turns of its own.
                if cli::names_command(&input.message.text, h.commands.iter().map(String::as_str)) {
                    return Err(HarnessError::Failed(
                        "Claude Code would run this message as its own slash command, which botd does not support. Start it with a space to send it to the model as text.".to_owned(),
                    ));
                }
                (
                    h.model != input.model,
                    h.mode != Some(input.permission_mode),
                )
            };
            if model {
                self.set_model(&input.model).await?;
            }
            if mode {
                self.set_mode(input.permission_mode).await?;
            }
            // The turn id names the message, so its lifecycle lines name it.
            let uuid = input.turn.as_uuid().to_string();
            let mut signal = self.inner.signal.subscribe();
            self.inner.map(|m| m.begin(input.turn, uuid.clone()));
            let line = wire::user_message(&uuid, &input.message.text);
            if let Err(e) = self.inner.write(&line).await {
                self.inner.map(|m| m.abandon(input.turn));
                return Err(e);
            }
            // Accepted, or already over: an end reported first settles it.
            let ours = |s: &TurnSignal| s.turn == Some(input.turn);
            let _ = signal.wait_for(|s| !ours(s) || s.accepted).await;
            Ok(())
        })
    }

    fn steer(&self, _input: SteerInput) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async { Err(HarnessError::Unsupported) })
    }

    fn interrupt(
        &self,
        thread: ThreadId,
        turn: TurnId,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let _ = thread;
            let ours = |s: &TurnSignal| s.turn == Some(turn);
            let mut signal = self.inner.signal.subscribe();
            self.inner.map(|m| m.request_interrupt(turn));
            let work = async {
                // Held until the CLI confirms the turn started.
                signal
                    .wait_for(|s| !ours(s) || s.started)
                    .await
                    .map_err(|_| HarnessError::SessionStopped)?;
                if ours(&signal.borrow()) {
                    self.inner.call(&json!({"subtype": "interrupt"})).await?;
                }
                signal
                    .wait_for(|s| !ours(s))
                    .await
                    .map_err(|_| HarnessError::SessionStopped)?;
                Ok(())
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
                    "Claude's permission prompt takes one option".to_owned(),
                ));
            };
            let answer = self
                .inner
                .map(|m| Some(m.answer(request, &option)))
                .ok_or(HarnessError::SessionStopped)?
                .map_err(HarnessError::Failed)?;
            self.inner.write(&answer.reply).await?;
            if let Some(mode) = answer.mode {
                // The CLI switches itself, so the next turn's mode is
                // compared with the one it runs now.
                if let Some(h) = lock(&self.inner.hosted).as_mut() {
                    h.mode = cli::permission_mode_named(&mode);
                }
            }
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
        Box::pin(async move {
            self.inner.shut_down(CLOSE_GRACE).await;
            if self.inner.reading.load(Ordering::SeqCst) {
                let mut stopped = self.inner.stopped.subscribe();
                let _ = stopped.wait_for(|s| *s).await;
            } else {
                // No process ever started, so no reader owns the channel.
                self.inner
                    .emit(HarnessEvent::Status(SessionStatus::Stopped))
                    .await;
                lock(&self.inner.events).take();
                self.inner.stopped.send_replace(true);
            }
        })
    }
}
