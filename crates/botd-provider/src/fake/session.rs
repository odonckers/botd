//! The fake's driver and session: the adapter side of the fake provider.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_domain::{
    ClosedStatus, Delta, Enforcement, Feature, ItemOutcome, ModelSelection, NativeThreadRef,
    PermissionMode, ProviderCapabilities, ProviderContent, ProviderInstanceId, RequestAnswer,
    RequestId, Steering, ThreadId, ThreadsPerSession, TurnId, TurnOutcome,
};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot, watch};

use super::child::{CHILD_ENV, LOG_ENV, SCRIPT_ENV};
use super::wire::{Op, Out, Request};
use crate::adapter::{
    BoxFuture, EnsureThread, ForkThread, OpenSession, Probe, ProviderDriver, ProviderError,
    ProviderSession, RollbackTarget, SESSION_EVENT_BUFFER, Session, SteerInput, TurnInput,
};
use crate::event::{ProviderEvent, SessionStatus, ThreadDisposition};
use crate::ids;
use crate::process::{OwnedProcess, ProcessLedger, ProgramSpec, Stderr};

/// How long a closing session waits for the fake to exit on its own.
const CLOSE_GRACE: Duration = Duration::from_millis(500);

/// How to start a fake provider process: a program run with [`CHILD_ENV`]
/// set, which calls [`run_child`](super::run_child). Tests point it at their
/// own test binary.
#[derive(Clone, Debug)]
pub struct FakeProgram {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl FakeProgram {
    /// A program that reads nothing and says nothing for ten minutes: a
    /// provider that never answers, or a helper left running.
    #[must_use]
    pub fn sleeper() -> Self {
        #[cfg(unix)]
        return Self {
            program: "/bin/sleep".into(),
            args: vec!["600".to_owned()],
        };
        #[cfg(windows)]
        return Self {
            program: PathBuf::from(
                std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()),
            )
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            args: [
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep 600",
            ]
            .map(str::to_owned)
            .to_vec(),
        };
    }
}

/// A provider instance backed by the fake.
pub struct FakeDriver {
    instance: ProviderInstanceId,
    capabilities: ProviderCapabilities,
    program: FakeProgram,
    script: String,
    log: Option<PathBuf>,
    ledger: Arc<ProcessLedger>,
}

impl FakeDriver {
    /// A driver whose every session plays `script`, logging to `log`.
    pub fn new(
        instance: ProviderInstanceId,
        program: FakeProgram,
        script: &str,
        log: Option<PathBuf>,
        ledger: Arc<ProcessLedger>,
    ) -> Self {
        Self {
            instance,
            capabilities: Self::capabilities(),
            program,
            script: script.to_owned(),
            log,
            ledger,
        }
    }

    /// The same driver declaring `capabilities` instead of what it really
    /// does, for a test of how the engine reads them.
    #[must_use]
    pub fn declaring(mut self, capabilities: ProviderCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// What the fake really does: it interrupts, resumes, asks before
    /// commands, and does nothing else optional.
    pub fn capabilities() -> ProviderCapabilities {
        ProviderCapabilities {
            permission_modes: BTreeSet::from([
                PermissionMode::ApprovalRequired,
                PermissionMode::AutoAcceptEdits,
                PermissionMode::Auto,
                PermissionMode::FullAccess,
            ]),
            enforcement: Enforcement::Native,
            threads_per_session: ThreadsPerSession::One,
            steering: Steering::None,
            features: BTreeSet::from([
                Feature::Interrupt,
                Feature::Resume,
                Feature::CommandApproval,
            ]),
        }
    }
}

impl ProviderDriver for FakeDriver {
    fn instance(&self) -> &ProviderInstanceId {
        &self.instance
    }

    fn capabilities(&self) -> &ProviderCapabilities {
        &self.capabilities
    }

    fn probe(&self) -> BoxFuture<'_, Probe> {
        Box::pin(async {
            Probe::Ready {
                version: "fake".to_owned(),
            }
        })
    }

    fn open_session(&self, request: OpenSession) -> BoxFuture<'_, Result<Session, ProviderError>> {
        Box::pin(async move {
            // What the engine said of the project, for a test to read.
            let trust = if request.trusted {
                "trusted"
            } else {
                "untrusted"
            };
            super::child::append(self.log.as_deref(), &format!("sent open_session {trust}"));
            // The endpoint the engine gave the session, and its token, for a
            // test to call it as the thread.
            if let Some(tools) = &request.tools {
                super::child::append(
                    self.log.as_deref(),
                    &format!(
                        "sent tools {} {} {}",
                        request.thread, tools.url, tools.token
                    ),
                );
            }
            // The test's own environment, so the test binary runs as it
            // would on its own, plus what makes it the fake.
            let mut env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
            env.push((CHILD_ENV.into(), "1".into()));
            env.push((SCRIPT_ENV.into(), self.script.clone().into()));
            if let Some(log) = &self.log {
                env.push((LOG_ENV.into(), log.clone().into_os_string()));
            }
            let mut process = self
                .ledger
                .spawn(ProgramSpec {
                    program: self.program.program.clone(),
                    args: self.program.args.iter().map(OsString::from).collect(),
                    cwd: request.cwd,
                    env,
                    stderr: Stderr::Kept,
                    thread: Some(request.thread),
                })
                .await
                .map_err(|e| ProviderError::Failed(format!("the fake did not start: {e}")))?;
            let stdin = process.child_mut().stdin.take().expect("piped stdin");
            let stdout = process.child_mut().stdout.take().expect("piped stdout");
            Ok(FakeSession::start(process, stdin, stdout, self.log.clone()))
        })
    }
}

/// The turn the session runs, as far as the fake has said.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
struct TurnSignal {
    turn: Option<(ThreadId, TurnId)>,
    started: bool,
    interrupt_requested: bool,
}

/// Where the fake's acknowledgement of one request goes: the native id it
/// returned, or its error.
type AckSender = oneshot::Sender<Result<Option<String>, String>>;

struct Inner {
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    acks: Mutex<BTreeMap<u64, AckSender>>,
    next_id: AtomicU64,
    turn: watch::Sender<TurnSignal>,
    /// Native request ids by botd id, for answers.
    requests: Mutex<BTreeMap<RequestId, String>>,
    process: Mutex<Option<OwnedProcess>>,
    events: Mutex<Option<mpsc::Sender<ProviderEvent>>>,
    /// Set by the reader when the process is gone and every turn reported.
    stopped: watch::Sender<bool>,
    /// Where the session logs each call it is asked to make, beside what
    /// the fake process logs.
    log: Option<PathBuf>,
}

/// A session with one fake process. It hosts one thread. Dropping it kills
/// the process group, closed or not.
pub struct FakeSession {
    inner: Arc<Inner>,
}

impl Drop for FakeSession {
    fn drop(&mut self) {
        // Dropping the process kills its group and removes its entry.
        drop(self.inner.process.lock().expect("process lock").take());
    }
}

impl FakeSession {
    fn start(
        process: OwnedProcess,
        stdin: ChildStdin,
        stdout: ChildStdout,
        log: Option<PathBuf>,
    ) -> Session {
        let (tx, events) = mpsc::channel(SESSION_EVENT_BUFFER);
        let _ = tx.try_send(ProviderEvent::Status(SessionStatus::Starting));
        let inner = Arc::new(Inner {
            stdin: tokio::sync::Mutex::new(Some(stdin)),
            acks: Mutex::new(BTreeMap::new()),
            next_id: AtomicU64::new(1),
            turn: watch::channel(TurnSignal::default()).0,
            requests: Mutex::new(BTreeMap::new()),
            process: Mutex::new(Some(process)),
            events: Mutex::new(Some(tx)),
            stopped: watch::channel(false).0,
            log,
        });
        tokio::spawn(read(Arc::clone(&inner), stdout));
        Session {
            runtime: Box::new(Self { inner }),
            events,
        }
    }
}

impl Inner {
    /// Logs a call the engine made, as `sent <what>`, whether or not it
    /// reaches the fake process.
    fn sent(&self, what: &str) {
        if let Some(path) = &self.log {
            super::child::append(Some(path), &format!("sent {what}"));
        }
    }

    /// Sends an event, waiting for room: a slow engine slows the read of
    /// the fake's output.
    async fn emit(&self, event: ProviderEvent) {
        let tx = self.events.lock().expect("events lock").clone();
        if let Some(tx) = tx {
            let _ = tx.send(event).await;
        }
    }

    /// Sends `op` and waits for its acknowledgement.
    async fn call(&self, op: Op) -> Result<Option<String>, ProviderError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.acks.lock().expect("acks lock").insert(id, tx);
        let mut line = serde_json::to_string(&Request { id, op }).expect("request encodes");
        line.push('\n');
        {
            let mut stdin = self.stdin.lock().await;
            let pipe = stdin.as_mut().ok_or(ProviderError::SessionStopped)?;
            if pipe.write_all(line.as_bytes()).await.is_err() || pipe.flush().await.is_err() {
                return Err(ProviderError::SessionStopped);
            }
        }
        match rx.await {
            Ok(Ok(native)) => Ok(native),
            Ok(Err(e)) => Err(ProviderError::Failed(e)),
            Err(_) => Err(ProviderError::SessionStopped),
        }
    }

    /// Ends the process: closes stdin, lets it exit for `grace`, then kills
    /// its group. The reader then sees the end of its output.
    async fn shut_down(&self, grace: Duration) {
        self.stdin.lock().await.take();
        let process = self.process.lock().expect("process lock").take();
        if let Some(process) = process {
            process.terminate(grace).await;
        }
    }
}

/// Reads the fake's output until it ends, then reports the open turn ended,
/// kills what is left of the process group, and closes the event channel.
async fn read(inner: Arc<Inner>, stdout: ChildStdout) {
    let mut lines = BufReader::new(stdout).lines();
    let mut hello = false;
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(out) = serde_json::from_str::<Out>(&line) else {
            if hello {
                eprintln!("fake session: unreadable line {line}");
            }
            // Before the hello, a test harness may print its own lines.
            continue;
        };
        hello = true;
        for event in on_output(&inner, out) {
            inner.emit(event).await;
        }
    }
    let signal = *inner.turn.borrow();
    if let Some((thread, turn)) = signal.turn {
        let outcome = if signal.interrupt_requested {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::Failed {
                message: "the provider process exited".to_owned(),
            }
        };
        inner
            .emit(ProviderEvent::TurnEnded {
                thread,
                turn,
                outcome,
                disposition: ThreadDisposition::Broken,
                prompt_dropped: false,
            })
            .await;
        inner.turn.send_modify(|s| s.turn = None);
    }
    inner
        .emit(ProviderEvent::Status(SessionStatus::Stopped))
        .await;
    inner.acks.lock().expect("acks lock").clear();
    inner.shut_down(Duration::ZERO).await;
    inner.events.lock().expect("events lock").take();
    inner.stopped.send_replace(true);
}

/// The events one line of the fake's output maps to, in order.
fn on_output(inner: &Inner, out: Out) -> Vec<ProviderEvent> {
    let current = inner.turn.borrow().turn;
    match out {
        Out::Hello { .. } => vec![ProviderEvent::Status(SessionStatus::Ready)],
        Out::Ack { id, native, error } => {
            if let Some(tx) = inner.acks.lock().expect("acks lock").remove(&id) {
                let _ = tx.send(error.map_or(Ok(native), Err));
            }
            vec![]
        }
        out => {
            let Some((thread, turn)) = current else {
                eprintln!("fake session: output with no turn running: {out:?}");
                return vec![];
            };
            turn_output(inner, thread, turn, out)
        }
    }
}

fn turn_output(inner: &Inner, thread: ThreadId, turn: TurnId, out: Out) -> Vec<ProviderEvent> {
    let event = match out {
        Out::Hello { .. } | Out::Ack { .. } => return vec![],
        Out::Started => {
            inner.turn.send_modify(|s| s.started = true);
            return vec![
                ProviderEvent::Status(SessionStatus::Running),
                ProviderEvent::TurnStarted { thread, turn },
            ];
        }
        Out::Item {
            id,
            content,
            outcome,
        } => ProviderEvent::Item {
            thread,
            turn,
            item: ids::item(thread, turn, &id),
            content,
            outcome,
        },
        Out::Closed { id, outcome } => ProviderEvent::ItemClosed {
            thread,
            turn,
            item: ids::item(thread, turn, &id),
            outcome,
        },
        Out::Delta {
            item,
            channel,
            text,
        } => ProviderEvent::Delta(Delta {
            thread,
            turn,
            item: ids::item(thread, turn, &item),
            channel,
            text,
        }),
        Out::Request { id, details } => {
            let request = ids::request(thread, turn, &id);
            inner
                .requests
                .lock()
                .expect("requests lock")
                .insert(request, id);
            return vec![
                ProviderEvent::Status(SessionStatus::Waiting),
                ProviderEvent::RequestOpened {
                    thread,
                    turn,
                    request,
                    details,
                },
            ];
        }
        Out::Usage { usage } => ProviderEvent::Usage {
            thread,
            turn,
            usage,
        },
        Out::Stray { id, text } => ProviderEvent::Item {
            thread: elsewhere(thread),
            turn,
            item: ids::item(elsewhere(thread), turn, &id),
            content: ProviderContent::AssistantMessage { text },
            outcome: Some(ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            }),
        },
        Out::Vanish => {
            // As an adapter that loses track of its turn: the process
            // exits next, and nothing reports the turn ended.
            inner.turn.send_modify(|s| *s = TurnSignal::default());
            return vec![];
        }
        Out::Ended {
            outcome,
            prompt_dropped,
            broken,
        } => {
            inner.turn.send_modify(|s| *s = TurnSignal::default());
            return vec![
                ProviderEvent::Status(SessionStatus::Ready),
                ProviderEvent::TurnEnded {
                    thread,
                    turn,
                    outcome,
                    disposition: if broken {
                        ThreadDisposition::Broken
                    } else {
                        ThreadDisposition::Reusable
                    },
                    prompt_dropped,
                },
            ];
        }
    };
    vec![event]
}

/// Another thread than `thread`, for a stray event.
fn elsewhere(thread: ThreadId) -> ThreadId {
    const STRAY: uuid::Uuid = uuid::Uuid::from_u128(0x7479_7433_2d73_7472_6179_0000_0000_0001);
    ThreadId::from_uuid(uuid::Uuid::new_v5(&STRAY, thread.as_uuid().as_bytes()))
}

impl ProviderSession for FakeSession {
    fn ensure_thread(
        &self,
        request: EnsureThread,
    ) -> BoxFuture<'_, Result<NativeThreadRef, ProviderError>> {
        Box::pin(async move {
            self.inner.sent("ensure_thread");
            let native = self
                .inner
                .call(Op::EnsureThread {
                    resume: request.resume.map(|n| n.0),
                })
                .await?
                .ok_or_else(|| ProviderError::Failed("no native thread".to_owned()))?;
            Ok(NativeThreadRef(native))
        })
    }

    fn start_turn(&self, input: TurnInput) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            self.inner.sent("start_turn");
            self.inner.turn.send_replace(TurnSignal {
                turn: Some((input.thread, input.turn)),
                started: false,
                interrupt_requested: false,
            });
            let result = self
                .inner
                .call(Op::StartTurn {
                    text: input.message.text,
                })
                .await;
            if result.is_err() {
                self.inner.turn.send_modify(|s| {
                    if s.turn == Some((input.thread, input.turn)) {
                        *s = TurnSignal::default();
                    }
                });
            }
            result.map(|_| ())
        })
    }

    fn steer(&self, _input: SteerInput) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async { Err(ProviderError::Unsupported) })
    }

    fn interrupt(
        &self,
        thread: ThreadId,
        turn: TurnId,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            self.inner.sent("interrupt");
            let ours = |s: &TurnSignal| s.turn == Some((thread, turn));
            let mut signal = self.inner.turn.subscribe();
            self.inner.turn.send_if_modified(|s| {
                let mark = ours(s) && !s.interrupt_requested;
                s.interrupt_requested |= mark;
                mark
            });
            let work = async {
                // Held until the provider confirms the turn started.
                signal
                    .wait_for(|s| !ours(s) || s.started)
                    .await
                    .map_err(|_| ProviderError::SessionStopped)?;
                if ours(&signal.borrow()) {
                    self.inner.call(Op::Interrupt).await?;
                }
                signal
                    .wait_for(|s| !ours(s))
                    .await
                    .map_err(|_| ProviderError::SessionStopped)?;
                Ok(())
            };
            tokio::time::timeout(timeout, work)
                .await
                .unwrap_or(Err(ProviderError::InterruptTimeout))
        })
    }

    fn answer(
        &self,
        thread: ThreadId,
        request: RequestId,
        answer: RequestAnswer,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async move {
            let _ = thread;
            self.inner.sent(&format!("answer {request}"));
            let native = self
                .inner
                .requests
                .lock()
                .expect("requests lock")
                .get(&request)
                .cloned()
                .ok_or_else(|| ProviderError::Failed(format!("request {request} is not open")))?;
            let RequestAnswer::Choose { option } = answer else {
                return Err(ProviderError::Failed(
                    "the fake asks only approvals".to_owned(),
                ));
            };
            self.inner
                .call(Op::Answer {
                    request: native,
                    option,
                })
                .await
                .map(|_| ())
        })
    }

    fn apply_model(
        &self,
        _thread: ThreadId,
        _model: ModelSelection,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async { Err(ProviderError::Unsupported) })
    }

    fn rollback(
        &self,
        _thread: ThreadId,
        _target: RollbackTarget,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async { Err(ProviderError::Unsupported) })
    }

    fn fork(&self, _request: ForkThread) -> BoxFuture<'_, Result<NativeThreadRef, ProviderError>> {
        Box::pin(async { Err(ProviderError::Unsupported) })
    }

    fn compact(&self, _thread: ThreadId) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(async { Err(ProviderError::Unsupported) })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.inner.shut_down(CLOSE_GRACE).await;
            let mut stopped = self.inner.stopped.subscribe();
            let _ = stopped.wait_for(|s| *s).await;
        })
    }
}
