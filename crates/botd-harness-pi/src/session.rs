//! One pi process hosting one thread.
//!
//! The process starts in [`ensure_thread`](HarnessSession::ensure_thread),
//! not when the session opens, because the tools pi may use are fixed by its
//! command line and the thread's limit is known only then. The session then
//! speaks pi's RPC on the process's pipes, and a reader task maps what pi
//! writes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_harness::domain::{
    ModelSelection, NativeThreadRef, PermissionMode, RequestAnswer, RequestId, ThreadId, TurnId,
    TurnOutcome,
};
use botd_harness::{
    BoxFuture, EnsureThread, FirstPromptIntro, ForkThread, HarnessError, HarnessEvent,
    HarnessSession, OwnedProcess, RollbackTarget, SESSION_EVENT_BUFFER, Session, SessionStatus,
    Skill, Stderr, SteerInput, ThreadDisposition, ToolEndpoint, TurnInput,
};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::launch::{self, ToolExtension};
use crate::process::Spawn;
use crate::redact::Redactor;
use crate::transport::{CallError, Reader, Transport};
use crate::turn::Mapper;
use crate::wire::{self, Frame, Model};

/// How long a closing session lets pi finish once its input closes.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// How long the reader waits for an exited process's stderr to drain.
const STDERR_DRAIN: Duration = Duration::from_millis(200);

/// What a session needs to start its process.
pub struct Launch {
    pub spawn: Arc<Spawn>,
    pub cwd: PathBuf,
    pub trusted: bool,
    /// botd's tool endpoint, when the thread has one.
    pub tools: Option<ToolEndpoint>,
    /// The folder pi keeps this profile's sessions in.
    pub session_dir: PathBuf,
    /// Credentials that are in pi's environment, and so in its commands'.
    pub secrets: Vec<String>,
    /// The skills botd hands pi, in the first prompt of a new session.
    pub skills: Vec<Skill>,
}

/// The thread the process hosts.
struct Hosted {
    thread: ThreadId,
    /// pi's session id.
    native: String,
}

struct Inner {
    launch: Launch,
    /// Hides the profile's keys and the endpoint's token wherever pi's own
    /// words reach botd's records.
    redactor: Redactor,
    transport: Mutex<Option<Arc<Transport>>>,
    hosted: Mutex<Option<Hosted>>,
    mapper: Mutex<Option<Mapper>>,
    /// The turn running now, so an interrupt can wait for its end.
    active: watch::Sender<Option<TurnId>>,
    process: Mutex<Option<OwnedProcess>>,
    /// The extension that hands pi botd's tools, removed with the session.
    extension: Mutex<Option<ToolExtension>>,
    /// What pi lists with `get_available_models`.
    models: Mutex<Vec<Model>>,
    /// The selection pi runs with, so a repeat is not sent again.
    applied: Mutex<Option<ModelSelection>>,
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

/// A session with one pi process. Dropping it kills the process group,
/// closed or not.
pub struct PiSession {
    inner: Arc<Inner>,
}

impl Drop for PiSession {
    fn drop(&mut self) {
        drop(lock(&self.inner.process).take());
        drop(lock(&self.inner.extension).take());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn failed(redactor: &Redactor, error: &CallError) -> HarnessError {
    match error {
        CallError::Refused(message) if signed_out(message) => HarnessError::SignInRequired,
        CallError::Refused(message) => {
            HarnessError::Failed(format!("pi refused: {}", redactor.text(message)))
        }
        CallError::Closed => HarnessError::SessionStopped,
    }
}

/// Whether pi's refusal says it has no credential for the model.
fn signed_out(message: &str) -> bool {
    message.starts_with("No API key found") || message.contains("/login")
}

impl PiSession {
    pub fn open(launch: Launch) -> Session {
        let (tx, events) = mpsc::channel(SESSION_EVENT_BUFFER);
        let _ = tx.try_send(HarnessEvent::Status(SessionStatus::Starting));
        let secrets = launch
            .secrets
            .iter()
            .cloned()
            .chain(launch.tools.as_ref().map(|endpoint| endpoint.token.clone()));
        let redactor = Redactor::new(secrets);
        let inner = Arc::new(Inner {
            launch,
            redactor,
            transport: Mutex::new(None),
            hosted: Mutex::new(None),
            mapper: Mutex::new(None),
            active: watch::channel(None).0,
            process: Mutex::new(None),
            extension: Mutex::new(None),
            models: Mutex::new(Vec::new()),
            applied: Mutex::new(None),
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
            let _ = tx.send(event).await;
        }
    }

    async fn call(&self, command: Value) -> Result<Value, HarnessError> {
        self.transport()?
            .call(command)
            .await
            .map_err(|e| failed(&self.redactor, &e))
    }

    /// Settles the open turn, if any, and tells the engine.
    async fn end_turn(&self, outcome: TurnOutcome, disposition: ThreadDisposition) {
        let turn = self.map(|m| m.active());
        let events = self.map(|m| m.end(outcome, disposition));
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

    /// pi finished everything it would do for the turn.
    async fn settled(&self, aborted: bool) {
        let outcome = self
            .map(|m| Some(m.outcome(aborted)))
            .unwrap_or(TurnOutcome::Completed);
        self.end_turn(outcome, ThreadDisposition::Reusable).await;
        self.emit(HarnessEvent::Status(SessionStatus::Ready)).await;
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
        let stderr = self.redactor.text(stderr.trim());
        if stderr.is_empty() {
            "the pi process exited".to_owned()
        } else {
            format!("the pi process exited: {stderr}")
        }
    }

    /// What pi writes: records of the turn become events, and a dialog an
    /// extension opens is dismissed, since botd shows pi's extensions no UI.
    async fn on_frame(&self, transport: &Transport, frame: Frame) {
        match frame {
            Frame::AgentSettled { aborted } => self.settled(aborted).await,
            Frame::ExtensionUiRequest {
                id: Some(id),
                method,
            } if wire::is_dialog(&method) => {
                let _ = transport.reply(wire::dismiss_dialog(&id)).await;
            }
            frame => {
                for event in self.map(|m| m.on_frame(frame)) {
                    self.emit(event).await;
                }
            }
        }
    }
}

/// Reads pi's output until it ends, then reports the open turn ended, kills
/// what is left of the process group and closes the event channel.
async fn read(inner: Arc<Inner>, transport: Arc<Transport>, stdout: tokio::process::ChildStdout) {
    let mut reader = Reader::new(stdout);
    while let Some(frame) = reader.next(&transport).await {
        inner.on_frame(&transport, frame).await;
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
    inner.end_turn(outcome, ThreadDisposition::Broken).await;
    inner
        .emit(HarnessEvent::Status(SessionStatus::Stopped))
        .await;
    inner.shut_down(Duration::ZERO).await;
    drop(lock(&inner.extension).take());
    lock(&inner.events).take();
    inner.stopped.send_replace(true);
}

/// The file of pi's session `id` in `dir`: pi names it
/// `<timestamp>_<id>.jsonl`. The id is matched against the names found, never
/// joined to a path, so it cannot name a file outside `dir`.
fn session_file(dir: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("_{id}.jsonl");
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(&suffix))
        })
        .collect();
    found.sort();
    found.pop()
}

/// Why a name means no model of the list.
enum Unresolved {
    /// No model has it, which a sign-in since pi started may change.
    Missing(String),
    Ambiguous(String),
}

/// The model of `models` that `name` means: pi's `provider/id`, or a bare id
/// that only one provider has.
fn resolve_model(models: &[Model], name: &str) -> Result<Model, Unresolved> {
    if let Some(model) = models.iter().find(|m| m.name() == name) {
        return Ok(model.clone());
    }
    let named: Vec<&Model> = models.iter().filter(|m| m.id == name).collect();
    match named[..] {
        [model] => Ok(model.clone()),
        [] => Err(Unresolved::Missing(format!(
            "pi has no model `{name}`. It lists: {}",
            if models.is_empty() {
                "none (is it signed in?)".to_owned()
            } else {
                models
                    .iter()
                    .map(Model::name)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ))),
        _ => Err(Unresolved::Ambiguous(format!(
            "more than one provider has a model `{name}`: name it as provider/{name}"
        ))),
    }
}

fn require_full_access(mode: PermissionMode) -> Result<(), HarnessError> {
    if mode == PermissionMode::FullAccess {
        Ok(())
    } else {
        Err(HarnessError::Failed(format!(
            "pi asks before nothing, so it runs only in the full_access permission mode, not {mode:?}"
        )))
    }
}

impl PiSession {
    /// Starts the process for `request` and opens the conversation.
    async fn start(&self, request: &EnsureThread) -> Result<NativeThreadRef, HarnessError> {
        require_full_access(request.permission_mode)?;
        let inner = &self.inner;
        let launch = &inner.launch;
        let extension = match &launch.tools {
            Some(endpoint) => Some(
                ToolExtension::create(&endpoint.url, &endpoint.token).map_err(|e| {
                    HarnessError::Failed(format!("botd's tools could not be handed to pi: {e}"))
                })?,
            ),
            None => None,
        };
        let args = launch::argv(
            &launch.session_dir,
            &request.tools,
            launch.trusted,
            extension.as_ref().map(ToolExtension::path).as_deref(),
        );
        *lock(&inner.extension) = extension;
        create_private_dir(&launch.session_dir)
            .map_err(|e| HarnessError::Failed(format!("{}: {e}", launch.session_dir.display())))?;
        let started = launch
            .spawn
            .start(args, &launch.cwd, Some(request.thread), Stderr::Kept, &[])
            .await
            .map_err(HarnessError::Failed)?;
        let transport = Arc::clone(&started.transport);
        *lock(&inner.transport) = Some(Arc::clone(&transport));
        *lock(&inner.mapper) = Some(Mapper::new(
            request.thread,
            launch.cwd.clone(),
            inner.redactor.clone(),
        ));
        *lock(&inner.process) = Some(started.process);
        inner.reading.store(true, Ordering::SeqCst);
        tokio::spawn(read(Arc::clone(inner), transport, started.stdout));

        let mut state = self.state().await?;
        if let Some(NativeThreadRef(id)) = &request.resume
            && state.session_id != *id
            && let Some(file) = session_file(&launch.session_dir, id)
        {
            let answer = self
                .stop_on_error(inner.call(wire::switch_session(&file)).await)
                .await?;
            if answer.get("cancelled").and_then(Value::as_bool) == Some(true) {
                inner.shut_down(Duration::ZERO).await;
                return Err(HarnessError::Failed(
                    "an extension of pi refused to open the thread's session".to_owned(),
                ));
            }
            state = self.state().await?;
            if state.session_id != *id {
                inner.shut_down(Duration::ZERO).await;
                return Err(HarnessError::Failed(format!(
                    "pi opened session {} where botd asked for {id}",
                    state.session_id
                )));
            }
        }
        // A session pi opened new has not seen the skills, whether botd asked
        // for a new one or the file of the one it asked to resume is gone and
        // pi started another.
        if request
            .resume
            .as_ref()
            .is_none_or(|NativeThreadRef(id)| state.session_id != *id)
        {
            inner.intro.set(&launch.skills);
        }
        *lock(&inner.hosted) = Some(Hosted {
            thread: request.thread,
            native: state.session_id.clone(),
        });
        self.refresh_models().await?;
        self.set_model(&request.model).await?;
        inner.emit(HarnessEvent::Status(SessionStatus::Ready)).await;
        Ok(NativeThreadRef(state.session_id))
    }

    /// pi's `get_state`, which also tells whether the process came up.
    async fn state(&self) -> Result<State, HarnessError> {
        let answer = match self.inner.call(wire::command("get_state")).await {
            Err(HarnessError::SessionStopped) => {
                // The reader records stderr before it closes the channel.
                let mut stopped = self.inner.stopped.subscribe();
                let _ = stopped.wait_for(|s| *s).await;
                return Err(HarnessError::Failed(self.inner.exit_reason()));
            }
            other => self.stop_on_error(other).await?,
        };
        let session_id = answer
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| HarnessError::Failed("pi reported no session id".to_owned()))?
            .to_owned();
        Ok(State { session_id })
    }

    /// Ends the process when a step of starting it fails, so a failed start
    /// leaves nothing running.
    async fn stop_on_error<T>(&self, result: Result<T, HarnessError>) -> Result<T, HarnessError> {
        if result.is_err() {
            self.inner.shut_down(Duration::ZERO).await;
        }
        result
    }

    async fn refresh_models(&self) -> Result<(), HarnessError> {
        let answer = self
            .inner
            .call(wire::command("get_available_models"))
            .await?;
        let models: Vec<Model> = answer
            .get("models")
            .and_then(|m| serde_json::from_value(m.clone()).ok())
            .unwrap_or_default();
        *lock(&self.inner.models) = models;
        Ok(())
    }

    fn hosts(&self, thread: ThreadId) -> Result<(), HarnessError> {
        match &*lock(&self.inner.hosted) {
            Some(h) if h.thread == thread => Ok(()),
            Some(_) => Err(HarnessError::Failed(
                "this pi process hosts another thread".to_owned(),
            )),
            None => Err(HarnessError::Failed("no thread is open".to_owned())),
        }
    }

    /// Switches pi to `selection`: the model by name, then its thinking level,
    /// which depends on the model.
    async fn set_model(&self, selection: &ModelSelection) -> Result<(), HarnessError> {
        if lock(&self.inner.applied).as_ref() == Some(selection) {
            return Ok(());
        }
        let thinking = selection.options.get("thinking");
        if let Some(key) = selection.options.keys().find(|k| *k != "thinking") {
            return Err(HarnessError::Failed(format!(
                "pi has no model option {key}"
            )));
        }
        if let Some(level) = thinking
            && !wire::THINKING_LEVELS.contains(&level.as_str())
        {
            return Err(HarnessError::Failed(format!(
                "`{level}` is not a pi thinking level: {}",
                wire::THINKING_LEVELS.join(", ")
            )));
        }
        let name = selection.model.0.trim();
        if !name.is_empty() && name != "default" {
            let mut found = resolve_model(&lock(&self.inner.models), name);
            if matches!(found, Err(Unresolved::Missing(_))) {
                // A model may have come with a sign-in since pi started.
                self.refresh_models().await?;
                found = resolve_model(&lock(&self.inner.models), name);
            }
            let model =
                found.map_err(|(Unresolved::Missing(why) | Unresolved::Ambiguous(why))| {
                    HarnessError::Failed(why)
                })?;
            self.inner.call(wire::set_model(&model)).await?;
        }
        if let Some(level) = thinking {
            self.inner.call(wire::set_thinking_level(level)).await?;
        }
        *lock(&self.inner.applied) = Some(selection.clone());
        Ok(())
    }
}

struct State {
    session_id: String,
}

fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

impl HarnessSession for PiSession {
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
                        "this pi process hosts another thread".to_owned(),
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
            require_full_access(input.permission_mode)?;
            if !input.message.attachments.is_empty() {
                return Err(HarnessError::Failed(
                    "the pi adapter does not send attachments yet".to_owned(),
                ));
            }
            self.set_model(&input.model).await?;
            let transport = self.inner.transport()?;
            let started = self.inner.map(|m| Some(m.begin(input.turn)));
            self.inner.active.send_replace(Some(input.turn));
            if let Some(event) = started {
                self.inner.emit(event).await;
            }
            self.inner
                .emit(HarnessEvent::Status(SessionStatus::Running))
                .await;
            let intro = self.inner.intro.pending();
            let text = match intro {
                Some(intro) => format!("{intro}\n\n{}", input.message.text),
                None => input.message.text.clone(),
            };
            let answer = match transport.call(wire::prompt(&text)).await {
                Ok(answer) => answer,
                Err(e) => {
                    self.inner.map(Mapper::abandon);
                    self.inner.active.send_replace(None);
                    return Err(failed(&self.inner.redactor, &e));
                }
            };
            // The agent has the prompt, and the intro with it.
            self.inner.intro.sent();
            // An extension command can consume the prompt, so no run starts
            // and no `agent_settled` will come.
            if answer.get("disposition").and_then(Value::as_str) == Some("handled") {
                self.inner.settled(false).await;
            }
            Ok(())
        })
    }

    fn steer(&self, input: SteerInput) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            self.hosts(input.thread)?;
            if !input.message.attachments.is_empty()
                || *self.inner.active.subscribe().borrow() != Some(input.turn)
            {
                return Err(HarnessError::SteerDeclined);
            }
            match self
                .inner
                .transport()?
                .call(wire::steer(&input.message.text))
                .await
            {
                Ok(_) => Ok(()),
                Err(CallError::Refused(_)) => Err(HarnessError::SteerDeclined),
                Err(CallError::Closed) => Err(HarnessError::SessionStopped),
            }
        })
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
            let transport = self.inner.transport()?;
            let work = async {
                // Queued messages would otherwise run after the abort.
                let _ = transport.call(wire::command("clear_queue")).await;
                // `abort` answers once pi is idle, and `agent_settled` ends
                // the turn after it.
                transport
                    .call(wire::command("abort"))
                    .await
                    .map_err(|e| failed(&self.inner.redactor, &e))?;
                active
                    .wait_for(|a| *a != Some(turn))
                    .await
                    .map(|_| ())
                    .map_err(|_| HarnessError::SessionStopped)
            };
            tokio::time::timeout(timeout, work)
                .await
                .unwrap_or(Err(HarnessError::InterruptTimeout))
        })
    }

    fn answer(
        &self,
        _thread: ThreadId,
        _request: RequestId,
        _answer: RequestAnswer,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        // pi opens no request: it asks before nothing.
        Box::pin(async {
            Err(HarnessError::Failed(
                "pi has no open request to answer".to_owned(),
            ))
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

    fn compact(&self, thread: ThreadId) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            self.hosts(thread)?;
            self.inner.call(wire::command("compact")).await.map(|_| ())
        })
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
