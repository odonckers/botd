//! The session of an API profile: the loop's tasks, the conversations of
//! the threads it hosts, and the session calls the engine makes.
//!
//! No child process runs the loop. A turn is a task of this session, and
//! only the commands it runs are processes. Closing or dropping the session
//! ends every task, and a task that ends kills its command's process group.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use botd_harness::domain::{
    ModelSelection, NativeThreadRef, PermissionMode, RequestAnswer, RequestId, ThreadId, Tools,
    TurnId,
};
use botd_harness::{
    BoxFuture, EnsureThread, ForkThread, HarnessError, HarnessEvent, HarnessSession, OpenSession,
    RollbackTarget, Skill, SteerInput, ToolEndpoint, TurnInput,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use bitloop::Conversation;
use bitloop_tools::redact::Redactor;

use crate::conversations;
use crate::driver::Config;
use crate::mcp::{Mcp, McpTool};
use crate::turn::{self, TurnCtx};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the session was opened for.
pub struct Launch {
    pub cwd: std::path::PathBuf,
    pub trusted: bool,
    pub tools: Option<ToolEndpoint>,
    /// The know-how botd hands the agent, which goes in the system prompt.
    pub skills: Vec<Skill>,
}

pub struct Inner {
    pub config: Arc<Config>,
    pub launch: Launch,
    pub events: Mutex<Option<mpsc::Sender<HarnessEvent>>>,
    threads: Mutex<HashMap<ThreadId, Arc<ThreadState>>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    pub root: CancellationToken,
    /// The secrets no tool output may carry: the profile's, and this
    /// session's tool token.
    pub redactor: Redactor,
    /// The tool endpoint, connected at the first turn that needs it.
    pub mcp: tokio::sync::Mutex<Option<(Mcp, Vec<McpTool>)>>,
}

pub struct ThreadState {
    pub id: ThreadId,
    /// The conversation's id, which botd records for the thread.
    pub native: NativeThreadRef,
    /// The conversation file.
    pub path: std::path::PathBuf,
    /// The conversation, which a running turn takes and gives back.
    pub conversation: Mutex<Option<Conversation>>,
    pub settings: Mutex<ThreadSettings>,
    pub active: Mutex<Option<Arc<Active>>>,
}

#[derive(Clone)]
pub struct ThreadSettings {
    pub model: String,
    pub mode: PermissionMode,
    pub tools: Tools,
}

/// A running turn, as the calls that reach into it see it.
pub struct Active {
    pub turn: TurnId,
    pub cancel: CancellationToken,
    pub steer: Mutex<Steer>,
    pub approvals: Mutex<HashMap<RequestId, oneshot::Sender<bool>>>,
    /// `true` once the turn's end has been reported.
    pub done: watch::Sender<bool>,
}

/// Messages sent while the turn runs, which the loop adds before its next
/// model call. Once the loop decides to stop it takes no more.
pub struct Steer {
    pub queue: Vec<String>,
    pub open: bool,
}

pub struct BitloopSession {
    inner: Arc<Inner>,
}

impl BitloopSession {
    pub fn new(config: Arc<Config>, request: OpenSession, tx: mpsc::Sender<HarnessEvent>) -> Self {
        let redactor = match &request.tools {
            Some(endpoint) => config.redactor.with([endpoint.token.as_str()]),
            None => config.redactor.clone(),
        };
        Self {
            inner: Arc::new(Inner {
                redactor,
                config,
                launch: Launch {
                    cwd: request.cwd,
                    trusted: request.trusted,
                    tools: request.tools,
                    skills: request.skills,
                },
                events: Mutex::new(Some(tx)),
                threads: Mutex::new(HashMap::new()),
                tasks: Mutex::new(Vec::new()),
                root: CancellationToken::new(),
                mcp: tokio::sync::Mutex::new(None),
            }),
        }
    }
}

/// Ending the session without closing it ends every task, which kills any
/// command's process group.
impl Drop for BitloopSession {
    fn drop(&mut self) {
        self.inner.root.cancel();
        for task in lock(&self.inner.tasks).drain(..) {
            task.abort();
        }
    }
}

impl Inner {
    fn thread(&self, id: ThreadId) -> Result<Arc<ThreadState>, HarnessError> {
        lock(&self.threads)
            .get(&id)
            .cloned()
            .ok_or_else(|| HarnessError::Failed("the thread has no conversation here".to_owned()))
    }

    fn sender(&self) -> Result<mpsc::Sender<HarnessEvent>, HarnessError> {
        lock(&self.events)
            .clone()
            .ok_or(HarnessError::SessionStopped)
    }

    fn conversation_path(&self, id: &str) -> std::path::PathBuf {
        conversations::file_of(&self.config.data_dir, &self.config.profile, id)
    }
}

impl ThreadState {
    /// The conversation, unless a turn has it.
    fn conversation<T>(&self, f: impl FnOnce(&mut Conversation) -> T) -> Result<T, HarnessError> {
        lock(&self.conversation)
            .as_mut()
            .map(f)
            .ok_or_else(|| failed("a turn is running: interrupt it first"))
    }
}

fn failed(e: impl std::fmt::Display) -> HarnessError {
    HarnessError::Failed(e.to_string())
}

fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, HarnessError> + Send + 'static,
) -> BoxFuture<'static, Result<T, HarnessError>> {
    Box::pin(async move {
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| failed(format!("a file task failed: {e}")))?
    })
}

impl HarnessSession for BitloopSession {
    fn ensure_thread(
        &self,
        request: EnsureThread,
    ) -> BoxFuture<'_, Result<NativeThreadRef, HarnessError>> {
        Box::pin(async move {
            let inner = &self.inner;
            if request.permission_mode == PermissionMode::Auto {
                return Err(failed(
                    "the API driver has no `auto` mode: botd asks as the permission mode says, and never guesses",
                ));
            }
            inner.sender()?;
            let settings = ThreadSettings {
                model: request.model.model.0.clone(),
                mode: request.permission_mode,
                tools: request.tools.clone(),
            };
            if let Ok(known) = inner.thread(request.thread) {
                *lock(&known.settings) = settings;
                return Ok(known.native.clone());
            }
            let conversation = {
                let thread = request.thread;
                let resume = request.resume.clone();
                let config = Arc::clone(&inner.config);
                blocking(move || {
                    let file =
                        |id: &str| conversations::file_of(&config.data_dir, &config.profile, id);
                    if let Some(native) = resume {
                        // The id names a file, so it must be a plain one: a
                        // recorded id with a path in it is a broken thread.
                        if !bitloop::conversation::is_plain_id(&native.0) {
                            return Err(failed(format!(
                                "the conversation {:?} cannot be resumed: it is not a conversation id",
                                native.0
                            )));
                        }
                        Conversation::resume(file(&native.0)).map_err(|e| {
                            failed(format!(
                                "the conversation {} cannot be resumed: {e}",
                                native.0
                            ))
                        })
                    } else {
                        let id = uuid::Uuid::new_v4().simple().to_string();
                        Conversation::create(file(&id), &id, &thread.to_string()).map_err(failed)
                    }
                })
                .await?
            };
            let native = NativeThreadRef(conversation.id().to_owned());
            let state = Arc::new(ThreadState {
                id: request.thread,
                native: native.clone(),
                path: conversation.path().to_owned(),
                conversation: Mutex::new(Some(conversation)),
                settings: Mutex::new(settings),
                active: Mutex::new(None),
            });
            lock(&inner.threads).insert(request.thread, state);
            Ok(native)
        })
    }

    fn start_turn(&self, input: TurnInput) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let inner = &self.inner;
            let thread = inner.thread(input.thread)?;
            let tx = inner.sender()?;
            if inner.root.is_cancelled() {
                return Err(HarnessError::SessionStopped);
            }
            if !input.message.attachments.is_empty() {
                return Err(failed(
                    "the API driver takes no attachments yet: send the text alone",
                ));
            }
            if input.permission_mode == PermissionMode::Auto {
                return Err(failed("the API driver has no `auto` mode"));
            }
            let (done, _) = watch::channel(false);
            let active = Arc::new(Active {
                turn: input.turn,
                cancel: inner.root.child_token(),
                steer: Mutex::new(Steer {
                    queue: Vec::new(),
                    open: true,
                }),
                approvals: Mutex::new(HashMap::new()),
                done,
            });
            {
                let mut slot = lock(&thread.active);
                if slot.is_some() {
                    return Err(failed("a turn is already running on this thread"));
                }
                *slot = Some(Arc::clone(&active));
            }
            {
                let mut settings = lock(&thread.settings);
                settings.model.clone_from(&input.model.model.0);
                settings.mode = input.permission_mode;
            }
            let ctx = TurnCtx::new(Arc::clone(inner), thread, active, tx, input.turn);
            let task = tokio::spawn(turn::run(ctx, input.message.text));
            let mut tasks = lock(&inner.tasks);
            tasks.retain(|t| !t.is_finished());
            tasks.push(task);
            Ok(())
        })
    }

    /// Adds the message before the model's next step. A turn whose loop has
    /// already decided to stop declines it, and it waits for the next turn.
    fn steer(&self, input: SteerInput) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            if !input.message.attachments.is_empty() {
                return Err(HarnessError::SteerDeclined);
            }
            let thread = self.inner.thread(input.thread)?;
            let active = lock(&thread.active).clone();
            let Some(active) = active.filter(|a| a.turn == input.turn) else {
                return Err(HarnessError::SteerDeclined);
            };
            let mut steer = lock(&active.steer);
            if !steer.open {
                return Err(HarnessError::SteerDeclined);
            }
            steer.queue.push(input.message.text);
            Ok(())
        })
    }

    fn interrupt(
        &self,
        thread: ThreadId,
        turn: TurnId,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let thread = self.inner.thread(thread)?;
            let active = lock(&thread.active).clone();
            let Some(active) = active.filter(|a| a.turn == turn) else {
                // Not running: it already ended, or was never started.
                return Ok(());
            };
            let mut done = active.done.subscribe();
            active.cancel.cancel();
            tokio::time::timeout(timeout, done.wait_for(|d| *d))
                .await
                .map_err(|_| HarnessError::InterruptTimeout)?
                .map_err(|_| HarnessError::SessionStopped)?;
            Ok(())
        })
    }

    fn answer(
        &self,
        thread: ThreadId,
        request: RequestId,
        answer: RequestAnswer,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let allowed = match answer {
                RequestAnswer::Choose { option } if option == turn::ALLOW => true,
                RequestAnswer::Choose { option } if option == turn::DENY => false,
                _ => return Err(failed("that is not one of the request's options")),
            };
            let thread = self.inner.thread(thread)?;
            let active = lock(&thread.active).clone();
            let waiting = active.and_then(|a| lock(&a.approvals).remove(&request));
            waiting
                .ok_or_else(|| failed("no request is waiting for that answer"))?
                .send(allowed)
                .map_err(|_| failed("the turn no longer waits for that answer"))
        })
    }

    fn apply_model(
        &self,
        thread: ThreadId,
        model: ModelSelection,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let thread = self.inner.thread(thread)?;
            lock(&thread.settings).model = model.model.0;
            Ok(())
        })
    }

    fn rollback(
        &self,
        thread: ThreadId,
        target: RollbackTarget,
    ) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let thread = self.inner.thread(thread)?;
            if lock(&thread.active).is_some() {
                return Err(failed("a turn is running: interrupt it first"));
            }
            let turn = match target {
                RollbackTarget::ThreadStart => None,
                RollbackTarget::Turn(turn) => Some(turn.to_string()),
            };
            thread
                .conversation(|c| c.rollback(turn.as_deref()))?
                .map_err(failed)
        })
    }

    fn fork(&self, request: ForkThread) -> BoxFuture<'_, Result<NativeThreadRef, HarnessError>> {
        Box::pin(async move {
            let inner = Arc::clone(&self.inner);
            let known = inner.thread(request.source).ok();
            if let Some(known) = &known
                && lock(&known.active).is_some()
            {
                return Err(failed("a turn is running: interrupt it first"));
            }
            let source = match known {
                Some(known) => known.path.clone(),
                None => conversations::find_by_thread(
                    &inner.config.data_dir,
                    &inner.config.profile,
                    request.source,
                )
                .ok_or_else(|| failed("the source thread has no conversation file"))?
                .path()
                .to_owned(),
            };
            blocking(move || {
                // Read the file as it is now: the session may not host the source.
                let source = Conversation::open(source).map_err(failed)?;
                let id = uuid::Uuid::new_v4().simple().to_string();
                let fork = source
                    .fork(
                        inner.conversation_path(&id),
                        &id,
                        &request.target.to_string(),
                        request.up_to.map(|t| t.to_string()).as_deref(),
                    )
                    .map_err(failed)?;
                Ok(NativeThreadRef(fork.id().to_owned()))
            })
            .await
        })
    }

    fn compact(&self, thread: ThreadId) -> BoxFuture<'_, Result<(), HarnessError>> {
        Box::pin(async move {
            let state = self.inner.thread(thread)?;
            if lock(&state.active).is_some() {
                return Err(failed("a turn is running: interrupt it first"));
            }
            let history = state.conversation(|c| c.context())?;
            if history.is_empty() {
                return Err(failed("there is nothing to compact"));
            }
            let model = lock(&state.settings).model.clone();
            let summary = turn::summarize(&self.inner, &model, history)
                .await
                .map_err(failed)?;
            state
                .conversation(|c| c.summarize(summary))?
                .map_err(failed)
        })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.inner.root.cancel();
            let tasks: Vec<_> = lock(&self.inner.tasks).drain(..).collect();
            for task in tasks {
                let _ = task.await;
            }
            // Every turn has reported its end: the channel may close.
            lock(&self.inner.events).take();
        })
    }
}
