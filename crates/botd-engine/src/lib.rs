//! The orchestration engine: accepts commands, decides events, persists
//! them, and supervises harness sessions.
//!
//! Each active thread is owned by one actor task, the only writer of its
//! stream ([`actor`]). The store runs on its own thread and commits what
//! the actors send it, grouping concurrent commits into one transaction
//! ([`store`]). What committed events owe outside their stream (starting a
//! turn, an interrupt, an answer, a settle) is recorded as a pending effect
//! in the same transaction and carried out by the thread's runner or a
//! settle task ([`effects`], [`runner`]).
//!
//! An actor that starts does for its thread what boot does: it settles a
//! turn left in flight, whose session cannot have survived, and picks up
//! the thread's pending effects. [`Engine::start`] kills the harness
//! processes the last server left, then starts an actor for every thread
//! that needs one and returns once each has recovered or failed to. An
//! actor that stops closes its session and starts again after a pause; a
//! thread whose batch the store refuses again after that stops until the
//! server restarts.
//!
//! What the engine does is also recorded as steps in the activity log
//! ([`steps`]). A step that belongs to a command, a turn's start and end, a
//! reply, a tool call, a decision, a refusal, commits with the command. The
//! rest, the prompt sent, the waits for the model, sessions opening and
//! closing, memory calls, go through a bounded queue that never makes a turn
//! wait.
//!
//! The engine knows harnesses only through `botd-harness`'s traits and
//! their declared capabilities.

mod access;
mod activity;
mod actor;
mod bots;
mod captures;
mod configure;
mod effects;
mod peer;
pub mod presets;
mod projects;
mod runner;
mod sessions;
mod skill;
mod steps;
mod store;
mod stream;
mod tasks;
mod tools;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use botd_domain::{
    ActivityAnswer, ActivityBound, ActivityQuery, Address, BotName, CommandId, Delta, LogId,
    MemoryAnswer, MemoryCall, Mind, Origin, ProfileId, ProjectCommand, ProjectId, RecordedEvent,
    StepKind, StreamId, ThreadCommand, ThreadId, Timestamp, TurnCheckpoint, TurnId,
};
use botd_harness::{BoxFuture, Reaped};
use botd_store::{EventRef, MAX_PAGE, NewStep, OpenError, Reader, Recorder, StoreError};
use tokio::sync::{broadcast, mpsc, oneshot};

// The types the engine's own API takes and returns, so a caller builds an
// engine and reads its answers without naming the crates below it.
pub use botd_domain::Identity;
#[cfg(feature = "fake")]
pub use botd_harness::fake;
pub use botd_harness::{
    AGENT_MARKER, Environment, HarnessDriver, ProcessLedger, ServerInstanceId, parent_of,
    runs_under_agent,
};
#[cfg(feature = "fake")]
pub use botd_memory::fake as fake_memory;
pub use botd_memory::{
    Client as MemoryClient, Deadlines as MemoryDeadlines, Target as MemoryTarget,
    Tokens as MemoryTokens,
};
#[cfg(feature = "testing")]
pub use botd_store::testing;
// What the server needs of the store without depending on it: the managed
// cluster and the database it opens, and what a commit answers.
pub use botd_store::{Cluster, ClusterError, ClusterSpec, Durability, Outcome, Target};
// Who asks the activity log, and why it may refuse.
pub use botd_store::{LogError as ActivityError, Viewer as ActivityViewer};

pub use crate::bots::{BotDecl, BotFailure, BotsConfig, ProjectModels};
pub use crate::captures::{CaptureRequest, Captured};
pub use crate::configure::{BotForm, ConfigError, Folder, FormEdit, Made, Planned};
pub use crate::peer::{
    PeerAccepted, PeerAuthority, PeerBinding, PeerError, PeerReceipt, PeerReview, PeerTask,
};
pub use crate::sessions::SessionCount;
pub use crate::steps::ActivityConfig;
pub use crate::tasks::{Handed, SubmitError, Submitted, TaskRequest};
pub use crate::tools::{AgentTool, Audience, ToolError};

use crate::activity::ActivityLog;
use crate::actor::Msg;
use crate::sessions::Sessions;
use crate::store::StoreHandle;

/// How many committed batches a subscriber may fall behind by before it
/// misses some and must read them back from the store.
const COMMITTED_BUFFER: usize = 1024;

/// How many deltas a subscriber may fall behind by before it misses some.
/// Deltas are best effort: the settled item replaces them.
const DELTA_BUFFER: usize = 1024;

/// What the engine needs to start.
pub struct EngineConfig {
    /// The daemon's name and its owner.
    pub identity: Identity,
    /// The PostgreSQL database that holds the log.
    pub database: Target,
    /// The SQLite `botd.db` that botd wrote before 0.2. If the file is there
    /// and the database holds no log yet, the log in it is imported, once,
    /// and the file is kept. `None` imports nothing.
    pub legacy_database: Option<PathBuf>,
    pub durability: Durability,
    /// This server's process ledger. Entries other servers left are reaped
    /// at start.
    pub ledger: Arc<ProcessLedger>,
    pub drivers: Vec<Arc<dyn HarnessDriver>>,
    pub checkpoints: Arc<dyn Checkpointer>,
    /// The folder harness sessions run in.
    pub workdir: PathBuf,
    /// The root of the `asks` project. A thread in the project with this
    /// root runs in a folder of its own under it, named for the thread.
    pub asks: PathBuf,
    /// How long an interrupt may take before the session is closed.
    pub interrupt_timeout: Duration,
    /// The deadline of every other harness call: opening a session,
    /// ensuring its thread, starting a turn, answering a request and
    /// closing. A call past it is abandoned and its session closed.
    pub call_timeout: Duration,
    /// How long a session may go with no turn in flight before it is
    /// closed. The thread's next turn opens a new one.
    pub session_idle_timeout: Duration,
    /// How many sessions each profile runs at once. A profile this leaves
    /// out has no cap; the server gives every profile its
    /// `profiles.<profile>.max_sessions`.
    pub max_sessions: BTreeMap<ProfileId, NonZeroUsize>,
    /// The memory server bots remember through, or why there is none.
    pub memory: Result<MemoryClient, String>,
    /// The bots the server loaded, or `None` when the bot files could not be
    /// read at all, in which case every bot stays as it is. They are known
    /// before any thread recovers, so a turn a bot has queued is started
    /// with its soul at boot. [`Engine::start`] sets them up once the
    /// threads have recovered, and [`Engine::set_bots`] replaces them when
    /// the files change.
    pub bots: Option<BotsConfig>,
    /// How the activity log is kept.
    pub activity: ActivityConfig,
    /// The URL of the agent tool endpoint, on a loopback address, which the
    /// server serves. A session of a bot's thread is told it and given a
    /// token for it. `None` gives the agents no endpoint.
    pub tool_endpoint: Option<String>,
}

/// Captures turn-end checkpoints. The seam for `botd-vcs`: until it is
/// wired in, [`NoCheckpoints`] settles every turn with none.
pub trait Checkpointer: Send + Sync {
    fn turn_end(&self, thread: ThreadId, turn: TurnId) -> BoxFuture<'_, TurnCheckpoint>;
}

/// Captures nothing.
pub struct NoCheckpoints;

impl Checkpointer for NoCheckpoints {
    fn turn_end(&self, _thread: ThreadId, _turn: TurnId) -> BoxFuture<'_, TurnCheckpoint> {
        Box::pin(async { TurnCheckpoint::NotCaptured })
    }
}

/// What [`Engine::start`] found and did before it returned.
#[derive(Debug)]
pub struct Boot {
    pub reaped: Reaped,
    /// Threads whose unsettled turn was settled.
    pub recovered: usize,
    /// Pending effects handed on.
    pub effects: usize,
    /// Threads whose actor stopped before it recovered them. Each is tried
    /// again in the background and answers [`EngineError::Unavailable`]
    /// until then: after a store failure until the store works, after a
    /// refusal once more. A thread the store refuses on that second try
    /// stops, and answers [`EngineError::ThreadStopped`] until the server
    /// restarts.
    pub unrecovered: Vec<Unrecovered>,
    /// The bots that could not be set up, which the engine has logged. The
    /// others were.
    pub bots: Vec<BotFailure>,
}

/// A thread [`Engine::start`] could not recover, and why.
#[derive(Debug)]
pub struct Unrecovered {
    pub thread: ThreadId,
    /// [`EngineError::Unavailable`] after a store failure,
    /// [`EngineError::Refused`] after a refusal. Never
    /// [`EngineError::ThreadStopped`]: a thread stops only when its
    /// second try is refused, after boot.
    pub error: EngineError,
}

#[derive(Debug)]
pub enum EngineError {
    Open(OpenError),
    Store(StoreError),
    Ledger(std::io::Error),
    /// The store failed and the outcome is unknown, the thread's actor is
    /// starting again, or the engine is stopping. Retry with the same
    /// command id.
    Unavailable,
    /// The store, or the domain, refused what the engine decided on its own:
    /// a bug in the engine, or in what it was given. A thread's actor starts
    /// again after the store refuses its batch.
    Refused(String),
    /// The command id was already used on another stream. Nothing was
    /// written. Send the command again under a new id.
    CommandIdTaken {
        stream: StreamId,
    },
    /// The command id is a version 5 UUID, which the engine keeps for the
    /// ids it derives. Nothing was decided or written. Send the command
    /// again under a version 7 UUID.
    ReservedCommandId(CommandId),
    /// The store refused the thread's batch again after its actor started
    /// again. The thread takes no commands until the server restarts; its
    /// log is untouched, so a fixed engine recovers it.
    ThreadStopped(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(e) => write!(f, "opening the store: {e}"),
            Self::Store(e) => write!(f, "reading the store: {e}"),
            Self::Ledger(e) => write!(f, "the process ledger: {e}"),
            Self::Unavailable => f.write_str("the engine is unavailable; retry with the same id"),
            Self::Refused(reason) => write!(f, "the store refused a batch: {reason}"),
            Self::CommandIdTaken { stream } => {
                write!(
                    f,
                    "the command id was already used on {stream}; use a new one"
                )
            }
            Self::ReservedCommandId(id) => write!(
                f,
                "command id {id} is a version 5 UUID, which the engine keeps for its own ids; use a version 7 UUID"
            ),
            Self::ThreadStopped(reason) => write!(
                f,
                "the thread is stopped until the server restarts: the store refused its batch twice: {reason}"
            ),
        }
    }
}

impl std::error::Error for EngineError {}

/// Why a curation call got no answer from the memory server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryError {
    /// The memory server does not offer the call, by its capabilities.
    Unsupported(String),
    /// No memory server is configured, or it cannot be reached.
    MemoryUnavailable(String),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(call) => write!(f, "the memory server does not offer `{call}`"),
            Self::MemoryUnavailable(why) => write!(f, "memory is unavailable: {why}"),
        }
    }
}

impl std::error::Error for MemoryError {}

/// The harness call deadlines, from [`EngineConfig`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct Timeouts {
    pub(crate) interrupt: Duration,
    pub(crate) call: Duration,
    pub(crate) idle: Duration,
}

pub(crate) struct Shared {
    store: StoreHandle,
    drivers: BTreeMap<ProfileId, Arc<dyn HarnessDriver>>,
    checkpoints: Arc<dyn Checkpointer>,
    workdir: PathBuf,
    asks: PathBuf,
    timeouts: Timeouts,
    sessions: Arc<Sessions>,
    log_id: LogId,
    committed: broadcast::Sender<Arc<[RecordedEvent]>>,
    deltas: broadcast::Sender<Delta>,
    actors: Mutex<Actors>,
    memory: Result<MemoryClient, String>,
    /// The bots the server declared.
    bots: Arc<bots::Registry>,
    /// Where the engine's steps go.
    steps: Recorder,
    log: Arc<ActivityLog>,
    /// The agent tool endpoint's URL, and the tokens of the sessions that
    /// may call it.
    tool_endpoint: Option<String>,
    tokens: Arc<tools::Tokens>,
    identity: Identity,
}

/// The thread actors, by thread.
struct Actors {
    /// Set by [`Engine::shutdown`]. No actor starts after it.
    stopping: bool,
    slots: HashMap<ThreadId, Slot>,
}

enum Slot {
    /// A running actor's control mailbox.
    Live(mpsc::UnboundedSender<Msg>),
    /// The actor stopped and a new one starts after a pause. Messages are
    /// refused until then, so client traffic cannot cut the pause short.
    Paused,
}

impl Shared {
    /// Whom the work an event of `thread` leads to acts for: the chain of
    /// that event's origin, which is the person or bot that sent what the
    /// thread is working on.
    pub(crate) async fn chain_of(
        &self,
        thread: ThreadId,
        event: EventRef,
    ) -> Result<Vec<Address>, EngineError> {
        let origin = self.origin_of(thread, event).await?;
        Ok(self.identity.acting_for(origin.as_ref()))
    }

    async fn origin_of(
        &self,
        thread: ThreadId,
        event: EventRef,
    ) -> Result<Option<botd_domain::Origin>, EngineError> {
        self.store
            .run(move |s| s.read(|r| r.required_origin_of(thread, event)))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)
    }

    fn actors(&self) -> std::sync::MutexGuard<'_, Actors> {
        // Nothing panics while holding the lock, and the table stays
        // consistent if something did.
        self.actors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Sends `msg` to the thread's actor, starting one if the thread has
    /// none. Refuses it while the engine is stopping or the thread's actor
    /// is pausing before it starts again.
    fn send(self: &Arc<Self>, thread: ThreadId, msg: Msg) {
        let mut actors = self.actors();
        if actors.stopping {
            return msg.refuse();
        }
        match actors.slots.get(&thread) {
            Some(Slot::Live(tx)) => {
                // An actor that stopped refuses what reached it, and this
                // send fails once it closed its mailbox.
                if let Err(mpsc::error::SendError(msg)) = tx.send(msg) {
                    msg.refuse();
                }
            }
            Some(Slot::Paused) => msg.refuse(),
            None => {
                let tx = actor::spawn(Arc::clone(self), thread, None, actor::Restarts::default());
                let _ = tx.send(msg);
                actors.slots.insert(thread, Slot::Live(tx));
            }
        }
    }

    /// Starts the thread's actor unless one runs or the engine is stopping.
    /// `ready` hears once it has recovered, or why it could not.
    fn start_actor(
        self: &Arc<Self>,
        thread: ThreadId,
        ready: Option<actor::Ready>,
        restarts: actor::Restarts,
    ) {
        let mut actors = self.actors();
        let running = matches!(actors.slots.get(&thread), Some(Slot::Live(tx)) if !tx.is_closed());
        if actors.stopping || running {
            return;
        }
        let tx = actor::spawn(Arc::clone(self), thread, ready, restarts);
        actors.slots.insert(thread, Slot::Live(tx));
    }

    /// Takes a stopped actor out of the table, if it is still the one
    /// there, and closes its mailbox. With `restarting`, the thread's slot
    /// pauses until the new actor starts.
    fn retire(
        &self,
        thread: ThreadId,
        me: &mpsc::UnboundedSender<Msg>,
        mailbox: &mut mpsc::UnboundedReceiver<Msg>,
        restarting: bool,
    ) {
        let mut actors = self.actors();
        if matches!(actors.slots.get(&thread), Some(Slot::Live(tx)) if tx.same_channel(me)) {
            if restarting {
                actors.slots.insert(thread, Slot::Paused);
            } else {
                actors.slots.remove(&thread);
            }
        }
        mailbox.close();
    }

    fn stopping(&self) -> bool {
        self.actors().stopping
    }

    /// Has the actor of each thread an effect is owed to, other than
    /// `except`, carry it out now. The effect is already pending in the
    /// store, so an actor that is not reached picks it up when it starts.
    /// Does not wait for them.
    fn wake(self: &Arc<Self>, owed: &[effects::Effect], except: Option<ThreadId>) {
        let targets: BTreeSet<ThreadId> = owed
            .iter()
            .map(|e| e.target)
            .filter(|target| Some(*target) != except)
            .collect();
        for target in targets {
            let (done, _) = oneshot::channel();
            self.send(target, Msg::Resume { done });
        }
    }
}

/// The engine. Cloning shares it.
#[derive(Clone)]
pub struct Engine {
    shared: Arc<Shared>,
}

impl Engine {
    /// Query only an existing actor. Never resume a thread to inspect it.
    pub async fn inspect_turn(
        &self,
        thread: ThreadId,
    ) -> Option<(TurnId, botd_domain::TurnObservation)> {
        let (reply, result) = oneshot::channel();
        {
            let actors = self.shared.actors();
            let Slot::Live(tx) = actors.slots.get(&thread)? else {
                return None;
            };
            if actors.stopping {
                return None;
            }
            tx.send(Msg::Inspect(reply)).ok()?;
        }
        result.await.ok().flatten()
    }

    /// Boots the engine: kills the process groups the last server left,
    /// opens the store, settles every unsettled turn, and hands on every
    /// pending effect. When it returns, no turn is unsettled except those
    /// it started since and those of the threads [`Boot::unrecovered`]
    /// names, which are tried again in the background as it says. One
    /// thread that cannot recover does not stop the others.
    pub async fn start(config: EngineConfig) -> Result<(Self, Boot), EngineError> {
        let ledger = Arc::clone(&config.ledger);
        let reaped = tokio::task::spawn_blocking(move || ledger.reap())
            .await
            .map_err(|e| EngineError::Ledger(std::io::Error::other(e)))?
            .map_err(EngineError::Ledger)?;
        for path in &reaped.unreadable {
            tracing::warn!(path = %path.display(), "the process ledger held an unreadable entry");
        }
        let (database, durability) = (config.database.clone(), config.durability);
        let legacy = config.legacy_database.clone();
        let (sink, attachments) = steps::open_sink(&config.activity).map_err(EngineError::Store)?;
        let store = {
            let (database, sink) = (database.clone(), sink.clone());
            tokio::task::spawn_blocking(move || {
                StoreHandle::open(&database, durability, legacy.as_deref(), sink)
            })
            .await
            .map_err(|e| EngineError::Ledger(std::io::Error::other(e)))?
            .map_err(EngineError::Open)?
        };
        let steps = steps::start(
            &database,
            durability,
            sink,
            &config.activity,
            config.identity.daemon_origin(&[]),
        )
        .map_err(EngineError::Store)?;
        let bots = Arc::new(bots::Registry::new(config.bots.as_ref()));
        let memory = config.memory.map(|client| {
            let scoped = client.scoped_socket();
            client.observed(steps::memory_observer(
                scoped,
                &steps,
                Arc::clone(&bots),
                config.identity.clone(),
            ))
        });
        let log_id = store
            .run(|s| s.log_id())
            .await
            .map_err(|_| EngineError::Unavailable)?;
        let engine = Self {
            shared: Arc::new(Shared {
                store,
                drivers: config
                    .drivers
                    .into_iter()
                    .map(|d| (d.profile().clone(), d))
                    .collect(),
                checkpoints: config.checkpoints,
                workdir: config.workdir,
                asks: config.asks,
                timeouts: Timeouts {
                    interrupt: config.interrupt_timeout,
                    call: config.call_timeout,
                    idle: config.session_idle_timeout,
                },
                sessions: Arc::new(Sessions::new(config.max_sessions)),
                log_id,
                committed: broadcast::channel(COMMITTED_BUFFER).0,
                deltas: broadcast::channel(DELTA_BUFFER).0,
                actors: Mutex::new(Actors {
                    stopping: false,
                    slots: HashMap::new(),
                }),
                memory,
                bots,
                steps,
                log: Arc::new(ActivityLog::new(database, attachments)),
                tool_endpoint: config.tool_endpoint,
                tokens: Arc::default(),
                identity: config.identity,
            }),
        };
        match engine.recover(reaped).await {
            Ok(mut boot) => {
                if let Some(bots) = config.bots {
                    boot.bots = engine.set_bots(bots).await;
                }
                Ok((engine, boot))
            }
            Err(e) => {
                engine.shutdown().await;
                Err(e)
            }
        }
    }

    /// Who this daemon is.
    pub fn identity(&self) -> &Identity {
        &self.shared.identity
    }

    /// Starts an actor for every thread with a turn in flight, a pending
    /// effect or a queued turn, and waits until each has recovered or
    /// stopped. One thread that cannot recover does not hold up the rest.
    async fn recover(&self, reaped: Reaped) -> Result<Boot, EngineError> {
        let mut threads = BTreeSet::new();
        threads.extend(
            self.read_all(
                |r, after| r.threads_with_active_turn(after, MAX_PAGE),
                |t| t.id,
            )
            .await?
            .into_iter()
            .map(|t| t.id),
        );
        threads.extend(
            self.read_all(|r, after| r.threads(after, MAX_PAGE), |t| t.id)
                .await?
                .into_iter()
                .filter(|t| t.queued_turns > 0)
                .map(|t| t.id),
        );
        let mut after = None;
        loop {
            let page = self
                .read(move |r| r.pending_effects(after, MAX_PAGE))
                .await?;
            let Some(last) = page.last() else { break };
            after = Some(last.position);
            threads.extend(page.iter().filter_map(|e| match e.target {
                StreamId::Thread(thread) => Some(thread),
                StreamId::Project(_) | StreamId::Bot(_) => None,
            }));
        }
        let mut ready = Vec::with_capacity(threads.len());
        for thread in threads {
            let (tx, rx) = oneshot::channel();
            self.shared
                .start_actor(thread, Some(tx), actor::Restarts::default());
            ready.push((thread, rx));
        }
        let mut boot = Boot {
            reaped,
            recovered: 0,
            effects: 0,
            unrecovered: Vec::new(),
            bots: Vec::new(),
        };
        for (thread, rx) in ready {
            match rx.await.unwrap_or(Err(EngineError::Unavailable)) {
                Ok(started) => {
                    boot.recovered += usize::from(started.recovered);
                    boot.effects += started.effects;
                }
                Err(error) => {
                    tracing::error!(thread = %thread, %error, "a thread did not recover at boot");
                    boot.unrecovered.push(Unrecovered { thread, error });
                }
            }
        }
        Ok(boot)
    }

    /// Every row of a paged thread query.
    async fn read_all<T: Send + 'static>(
        &self,
        page: impl Fn(&mut Reader<'_>, Option<ThreadId>) -> Result<Vec<T>, StoreError>
        + Send
        + Sync
        + Copy
        + 'static,
        key: impl Fn(&T) -> ThreadId,
    ) -> Result<Vec<T>, EngineError> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let rows = self.read(move |r| page(r, after)).await?;
            let Some(last) = rows.last() else { break };
            after = Some(key(last));
            all.extend(rows);
        }
        Ok(all)
    }

    fn owner_device(&self, origin: &botd_domain::Origin) -> bool {
        matches!(origin.via(), botd_domain::Via::Device { .. })
            && origin.author() == self.shared.identity.owner()
            && origin.on_behalf_of().is_empty()
    }

    /// Dispatches a client command to its thread. A command id seen before
    /// returns its first outcome and changes nothing. A command the
    /// thread's profile does not allow is rejected. While the
    /// engine shuts down, every command is [`EngineError::Unavailable`].
    /// A version 5 command id is [`EngineError::ReservedCommandId`], before
    /// anything is decided.
    pub async fn dispatch(
        &self,
        thread: ThreadId,
        id: CommandId,
        origin: Origin,
        command: ThreadCommand,
    ) -> Result<Outcome, EngineError> {
        if effects::is_derived(id) {
            self.shared.steps.record(steps::refused(
                &steps::Whose::of_thread(thread, origin),
                id,
                Some(&command),
                &steps::Refusal::ReservedId,
            ));
            return Err(EngineError::ReservedCommandId(id));
        }
        if matches!(command, ThreadCommand::AnswerDecision { .. }) && !self.owner_device(&origin) {
            let reason = "a decision requires the owner's device";
            self.shared.steps.record(
                steps::Whose::of_thread(thread, origin).point(StepKind::BotAccessRefused, reason),
            );
            return Err(EngineError::Refused(reason.into()));
        }
        let (reply, rx) = oneshot::channel();
        self.shared.send(
            thread,
            Msg::Client {
                id,
                command,
                origin,
                reply,
            },
        );
        rx.await.map_err(|_| EngineError::Unavailable)?
    }

    /// Dispatches a client command to its project. Like
    /// [`dispatch`](Self::dispatch), a command id seen before returns its
    /// first outcome and changes nothing, a version 5 id is
    /// [`EngineError::ReservedCommandId`], and every command is
    /// [`EngineError::Unavailable`] once the engine shuts down. A project
    /// command owes nothing outside its stream, so it is decided and
    /// committed on the store's own thread, one at a time.
    pub async fn dispatch_project(
        &self,
        project: ProjectId,
        id: CommandId,
        origin: Origin,
        command: ProjectCommand,
    ) -> Result<Outcome, EngineError> {
        if effects::is_derived(id) {
            return Err(EngineError::ReservedCommandId(id));
        }
        if self.shared.stopping() {
            return Err(EngineError::Unavailable);
        }
        self.project_fact(project, id, origin, command).await
    }

    /// Scoped sockets accept curation only from the local owner, even for
    /// capability queries. A paired device cannot borrow that authority.
    pub fn scoped_memory(&self) -> bool {
        self.shared
            .memory
            .as_ref()
            .is_ok_and(MemoryClient::scoped_socket)
    }

    /// Passes a curation call to the memory server as `bot`'s agent and
    /// returns what it answered, a refusal included. Who may send which
    /// call is the caller's to enforce.
    pub async fn curate_memory(
        &self,
        origin: Origin,
        bot: &BotName,
        mind: Mind,
        call: MemoryCall,
    ) -> Result<MemoryAnswer, MemoryError> {
        let memory = self
            .shared
            .memory
            .as_ref()
            .map_err(|why| MemoryError::MemoryUnavailable(why.clone()))?;
        let agent = if memory.scoped_socket() {
            let directory = self.directory();
            let binding = directory
                .named(bot.as_str())
                .filter(|decl| {
                    !decl.internal()
                        && origin == self.identity().local_origin()
                        && mind == Mind::Bot
                })
                .and_then(|decl| directory.memory_agent(decl.id, bot));
            let Some(agent) = binding else {
                tracing::warn!("scoped memory curation refused");
                return Ok(MemoryAnswer::Refused {
                    code: botd_domain::MemoryRefusal::Forbidden,
                    message: "Memory access denied.".to_owned(),
                });
            };
            agent
        } else {
            bot.clone()
        };
        // The client answers a refusal of the call itself as
        // `MemoryAnswer::Refused`; one left here refused the capabilities.
        memory
            .acting(origin)
            .curate(&agent, mind, call)
            .await
            .map_err(|e| match e {
                botd_memory::Error::Unsupported { call } => MemoryError::Unsupported(call),
                other => MemoryError::MemoryUnavailable(other.to_string()),
            })
    }

    /// Answers a request for the activity log as `viewer`: the user reads
    /// everything, and an agent only the rows of its own role. Who may ask
    /// as whom is the caller's to enforce.
    pub async fn read_activity(
        &self,
        viewer: ActivityViewer,
        query: ActivityQuery,
    ) -> Result<ActivityAnswer, ActivityError> {
        Arc::clone(&self.shared.log).ask(viewer, query).await
    }

    /// Deletes the steps recorded before `before`, a duration ago, a date
    /// or an RFC 3339 instant, and the body files no step left links, and
    /// records that it did. Returns how many steps. Never deletes an event.
    /// Only an operator may ask.
    pub async fn prune_activity(
        &self,
        origin: Origin,
        before: ActivityBound,
    ) -> Result<u64, ActivityError> {
        let log = Arc::clone(&self.shared.log);
        let asked = match &before {
            ActivityBound::Ago(_) => format!("more than {before} ago"),
            ActivityBound::At(_) => format!("before {before}"),
        };
        let pruned = tokio::task::spawn_blocking(move || log.prune(&before))
            .await
            .map_err(|e| ActivityError::Unavailable(format!("the prune did not finish: {e}")))??;
        self.shared.steps.record(NewStep::point(
            origin,
            StepKind::LogPruned,
            format!(
                "pruned {} steps and {} body files recorded {asked}{}",
                pruned.steps,
                pruned.bodies,
                match pruned.left {
                    0 => String::new(),
                    left => format!("; {left} could not be removed and stay queued"),
                }
            ),
        ));
        Ok(pruned.steps)
    }

    /// Records a step the daemon itself took, outside any command: what the
    /// server did, such as a notification it sent. The step is the daemon's
    /// and goes through the recorder's queue, so this never waits.
    pub fn record_daemon_step(
        &self,
        kind: StepKind,
        summary: String,
        body: serde_json::Value,
        thread: Option<ThreadId>,
    ) {
        let step =
            NewStep::point(self.shared.identity.daemon_origin(&[]), kind, summary).with_body(body);
        self.shared.steps.record(match thread {
            Some(thread) => step.on_thread(thread),
            None => step,
        });
    }

    /// Sets how a worker's project gives it a profile and model, for a bot
    /// whose file names no model.
    pub fn set_project_models(&self, models: ProjectModels) {
        self.shared.bots.set_project_models(models);
    }

    /// Sets `store.inline_limit`: the largest step body kept in its row.
    /// It applies to bodies written after this returns.
    pub fn set_inline_limit(&self, bytes: usize) {
        self.shared.steps.sink().set_inline_limit(bytes);
    }

    /// Waits until every step recorded so far is in the database, for at
    /// most `limit`, and says whether it is. For a test, or a status that
    /// must not lag.
    pub async fn flush_steps(&self, limit: Duration) -> bool {
        let steps = self.shared.steps.clone();
        tokio::task::spawn_blocking(move || steps.flush(limit))
            .await
            .unwrap_or(false)
    }

    /// How many sessions `profile` runs now, and its cap.
    pub fn sessions(&self, profile: &ProfileId) -> SessionCount {
        self.shared.sessions.count(profile)
    }

    /// The id of the log this engine writes. A new database has a new one.
    pub fn log_id(&self) -> LogId {
        self.shared.log_id
    }

    /// Every batch of committed events, from now on, each once it is
    /// durable. A subscriber that falls more than a buffer behind gets
    /// [`broadcast::error::RecvError::Lagged`] and reads what it missed
    /// from the store by sequence. Batches of different streams can arrive
    /// out of sequence order: a subscriber that needs the whole log in
    /// order reads a gap from the store, where every published batch is
    /// already durable.
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<[RecordedEvent]>> {
        self.shared.committed.subscribe()
    }

    /// Streaming output, from now on. Never stored, and a slow subscriber
    /// misses some; the settled item is authoritative. Kept apart from
    /// [`subscribe`](Self::subscribe) so a flood of deltas never pushes
    /// committed events out of a subscriber's buffer.
    pub fn subscribe_deltas(&self) -> broadcast::Receiver<Delta> {
        self.shared.deltas.subscribe()
    }

    /// Runs `f` against one consistent snapshot of the store.
    pub async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Reader<'_>) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, EngineError> {
        self.shared
            .store
            .run(move |s| s.read(f))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)
    }

    /// Stops taking commands and closes every harness session, which
    /// terminates their process groups. Every harness call in flight is
    /// cut short, and each close is bounded by the call deadline, so a
    /// stuck harness or checkpointer cannot hold it up. A harness start
    /// cut short while its ledger entry was being written never runs its
    /// program; its process is killed when that write returns, which can be
    /// just after this does.
    pub async fn shutdown(&self) {
        let actors: Vec<_> = {
            let mut actors = self.shared.actors();
            actors.stopping = true;
            actors
                .slots
                .drain()
                .filter_map(|(_, slot)| match slot {
                    Slot::Live(tx) => Some(tx),
                    Slot::Paused => None,
                })
                .collect()
        };
        let mut stopped = Vec::with_capacity(actors.len());
        for actor in actors {
            let (done, rx) = oneshot::channel();
            if actor.send(Msg::Shutdown { done }).is_ok() {
                stopped.push(rx);
            }
        }
        for rx in stopped {
            let _ = rx.await;
        }
        // The steps the actors and runners just recorded, so a caller that
        // stops the database next loses none.
        self.flush_steps(steps::FLUSH_AT_SHUTDOWN).await;
        // The log's connections, which hold the database's roles in use.
        let log = Arc::clone(&self.shared.log);
        let _ = tokio::task::spawn_blocking(move || log.close()).await;
    }
}

/// The wall clock, as the domain stamps events.
pub(crate) fn now() -> Timestamp {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    Timestamp(i64::try_from(millis).unwrap_or(i64::MAX))
}
