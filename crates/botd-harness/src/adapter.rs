//! The two traits every adapter implements: a driver per configured
//! profile, and a session per native process or connection.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use botd_domain::{
    HarnessCapabilities, ModelSelection, NativeThreadRef, PermissionMode, ProfileId, RequestAnswer,
    RequestId, ThreadId, Tools, TurnId, UserMessage,
};
use tokio::sync::mpsc;

use crate::event::HarnessEvent;

/// A boxed future, so the traits can be used as `dyn` objects: the engine
/// holds adapters only through the interface.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One configured profile: one account on one harness.
pub trait HarnessDriver: Send + Sync {
    fn profile(&self) -> &ProfileId;

    /// What the harness can do. The engine and clients offer nothing else.
    fn capabilities(&self) -> &HarnessCapabilities;

    /// Whether the CLI is installed and signed in. Passive: it starts no
    /// MCP server and no hook, sends no prompt and triggers no sign-in. An
    /// adapter whose protocol has no other way to learn the sign-in state may
    /// open a session with no prompt, no MCP server and no project, in an
    /// empty temporary folder, and end it.
    fn probe(&self) -> BoxFuture<'_, Probe>;

    /// Whether this profile can serve a bot or worker as well as a plain
    /// session. A missing tool endpoint must never change the answer.
    fn accepts_bot_sessions(&self) -> bool {
        true
    }

    /// Require a fresh message directly from the daemon's local owner
    /// on each turn, except for the narrow opt-ins below. Never issue an
    /// agent token, even for a worker the local owner approves.
    fn requires_direct_owner(&self) -> bool {
        false
    }

    /// Permit an owner-only standing thread to answer one local text task
    /// per turn. The engine checks the original inbox sender, isolates the
    /// session and records only an explicit final outcome. Never enables tools.
    fn answers_owner_tasks(&self) -> bool {
        false
    }

    /// Permit one proposal from a direct owner task and a final text
    /// turn on its approved worker's result. No agent token is granted.
    fn coordinates_owner_tasks(&self) -> bool {
        false
    }

    /// Restrict this profile to the first turn of a worker the local owner
    /// explicitly approved. Requires direct owner checks and no tools.
    fn requires_owner_worker_approval(&self) -> bool {
        false
    }

    /// Starts a native process or connection.
    ///
    /// Bounded by the engine's call deadline, like the session calls (see
    /// [`HarnessSession`]). An open dropped part way must leave no process
    /// running.
    fn open_session(&self, request: OpenSession) -> BoxFuture<'_, Result<Session, HarnessError>>;
}

/// What [`HarnessDriver::probe`] found. A missing or unsupported CLI is a
/// status, not an error.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Probe {
    Ready { version: String },
    SignInRequired { version: String },
    NotInstalled,
    UnsupportedVersion { version: String },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OpenSession {
    /// The folder the harness works in.
    pub cwd: PathBuf,
    /// The thread this session serves. The adapter records it with the
    /// harness process, so the server can tell the thread's own agent.
    pub thread: ThreadId,
    /// Whether the user trusts the session's project. An adapter loads the
    /// project's own agent configuration, such as its hooks and MCP servers,
    /// only when this is true.
    pub trusted: bool,
    /// The endpoint the agent calls back into the daemon through, when the
    /// thread has one. An adapter hands it to the harness as the harness
    /// takes an MCP server, and keeps the token out of every command line.
    pub tools: Option<ToolEndpoint>,
    /// The know-how botd hands the agent, in the way the harness takes it.
    /// An adapter that has no way to hand a skill over leaves them out, and
    /// never writes one into the user's project.
    pub skills: Vec<Skill>,
}

/// One piece of know-how for an agent: what it is for, and the text the
/// agent reads when it applies.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Skill {
    /// The skill's name, lowercase words joined by hyphens.
    pub name: String,
    /// When the agent should use it, in one line.
    pub description: String,
    /// The skill's text, in Markdown.
    pub body: String,
}

/// The skills as one block of text for an agent that has no system prompt
/// to put them in, or `None` when there are none.
pub fn skills_text(skills: &[Skill]) -> Option<String> {
    let blocks: Vec<String> = skills
        .iter()
        .map(|skill| {
            format!(
                "<skill name=\"{}\">\n{}\n</skill>",
                skill.name,
                skill.body.trim_end()
            )
        })
        .collect();
    (!blocks.is_empty()).then(|| blocks.join("\n\n"))
}

/// The skills an adapter puts ahead of the first prompt of a session that
/// has no system prompt to hold them.
///
/// The adapter sets it when it opens a session that is new to the agent, asks
/// for it with [`pending`](Self::pending) when it sends a prompt, and calls
/// [`sent`](Self::sent) once the agent has accepted that prompt. A prompt the
/// agent did not accept leaves the intro for the next one, so the agent
/// is never left without the skills.
#[derive(Default)]
pub struct FirstPromptIntro(std::sync::Mutex<Option<String>>);

impl FirstPromptIntro {
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Holds `skills` as the intro of the next prompt, or nothing when there
    /// are none.
    pub fn set(&self, skills: &[Skill]) {
        *self.slot() = skills_text(skills);
    }

    /// The intro the next prompt carries, left in place until [`sent`].
    ///
    /// [`sent`]: Self::sent
    pub fn pending(&self) -> Option<String> {
        self.slot().clone()
    }

    /// The agent accepted the prompt that carried the intro.
    pub fn sent(&self) {
        *self.slot() = None;
    }
}

/// Where an agent reaches the daemon's tools, and the token that says whose
/// call it is. The token is void once the session closes.
#[derive(Clone, PartialEq, Eq)]
pub struct ToolEndpoint {
    /// The URL of the endpoint, on a loopback address.
    pub url: String,
    /// The bearer token of the thread the session serves.
    pub token: String,
}

impl fmt::Debug for ToolEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolEndpoint")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// How many events a session buffers before its sender waits. Adapters
/// create their channel with this capacity.
pub const SESSION_EVENT_BUFFER: usize = 256;

/// An open session and its event channel.
pub struct Session {
    pub runtime: Box<dyn HarnessSession>,
    /// Every event of every thread the session hosts, in the order the
    /// harness produced them. It ends when the process is gone, after the
    /// session reported every open turn ended.
    ///
    /// The channel is bounded. The adapter awaits room for each event, so
    /// an engine that falls behind slows the adapter's read of the
    /// harness's output, and the harness blocks on its own pipe, instead
    /// of memory growing without bound.
    pub events: mpsc::Receiver<HarnessEvent>,
}

/// One native process or connection. It may host several threads.
///
/// Every call is in botd ids; the adapter keeps the native ids. An optional
/// call the harness lacks returns [`HarnessError::Unsupported`], and the
/// capabilities said so first.
///
/// # Deadlines and cancellation
///
/// The engine bounds every call. [`interrupt`](Self::interrupt) gets its
/// `timeout` and a margin; every other call, and
/// [`HarnessDriver::open_session`], gets the engine's call deadline. The
/// engine drops a call's future when the deadline passes, and also when an
/// interrupt or a close for the session arrives while the call is in
/// flight. After a dropped call the engine trusts nothing about the
/// session: it calls [`close`](Self::close), itself bounded, and drops the
/// session if that does not finish in time. An adapter therefore:
///
/// - may have any call's future dropped at any await point, and must be
///   able to clean up what it left in `close` or on drop;
/// - terminates the process group when the session is dropped, closed or
///   not;
/// - sends events with backpressure (see [`Session::events`]). The engine
///   keeps taking events while a call is in flight, so a call whose
///   acknowledgement sits behind events not yet taken is only delayed.
///
/// The engine makes one call at a time on a session. An interrupt that
/// arrives while another call is in flight is not passed on beside it:
/// the engine drops the call and closes the session, which ends the turn.
/// An interrupt that arrives while the session closes waits for the
/// close, so for at most the call deadline.
///
/// # What the engine does with events
///
/// - An event for a thread other than the one the engine named is
///   dropped, and logged.
/// - [`HarnessEvent::Status`] is not used yet.
/// - A [`HarnessEvent::TurnEnded`] whose disposition is
///   [`ThreadDisposition::Broken`](crate::ThreadDisposition::Broken)
///   closes the session; the thread's next turn opens a new one.
/// - When [`start_turn`](Self::start_turn) fails or its future is
///   dropped, or an answer is refused, the engine ends the turn itself and
///   closes the session. The adapter need not report that turn ended, and
///   the engine drops such a report made while it closes the session.
/// - A turn's end reported while the session closes is recorded once the
///   session is dropped, so the turn settles only once its process group
///   is gone. Report a turn ended at any other time only once the harness
///   has stopped working on it.
pub trait HarnessSession: Send + Sync {
    /// Creates the thread's native conversation, or resumes `resume`.
    /// Returns the reference to record for the next resume.
    ///
    /// The engine calls it before every turn it starts on the session. If
    /// the profile declares it can resume, `resume` is the reference the
    /// engine last recorded for it.
    /// Return that same reference when the session resumed it or already
    /// hosts it, and a new one only when the session started a new native
    /// conversation. The engine records a new reference before it starts
    /// the turn.
    fn ensure_thread(
        &self,
        request: EnsureThread,
    ) -> BoxFuture<'_, Result<NativeThreadRef, HarnessError>>;

    /// Returns once the harness accepted the turn. Progress and the
    /// terminal status arrive as events.
    fn start_turn(&self, input: TurnInput) -> BoxFuture<'_, Result<(), HarnessError>>;

    /// Gives a running turn another message. [`HarnessError::SteerDeclined`]
    /// means the harness will not take this one mid-turn.
    fn steer(&self, input: SteerInput) -> BoxFuture<'_, Result<(), HarnessError>>;

    /// Stops a turn. An interrupt asked for before the harness confirmed
    /// the turn started is held until then. Returns once the turn ended, or
    /// [`HarnessError::InterruptTimeout`] if it did not within `timeout`;
    /// the caller then closes the session, which ends the turn.
    fn interrupt(
        &self,
        thread: ThreadId,
        turn: TurnId,
        timeout: Duration,
    ) -> BoxFuture<'_, Result<(), HarnessError>>;

    /// Passes a user's answer to an open request, with the harness's own
    /// option ids unchanged.
    fn answer(
        &self,
        thread: ThreadId,
        request: RequestId,
        answer: RequestAnswer,
    ) -> BoxFuture<'_, Result<(), HarnessError>>;

    /// Applies a model selection to the running process.
    fn apply_model(
        &self,
        thread: ThreadId,
        model: ModelSelection,
    ) -> BoxFuture<'_, Result<(), HarnessError>>;

    /// Rolls the native conversation back.
    fn rollback(
        &self,
        thread: ThreadId,
        target: RollbackTarget,
    ) -> BoxFuture<'_, Result<(), HarnessError>>;

    /// Copies a native conversation into a new thread.
    fn fork(&self, request: ForkThread) -> BoxFuture<'_, Result<NativeThreadRef, HarnessError>>;

    /// Compacts the native conversation.
    fn compact(&self, thread: ThreadId) -> BoxFuture<'_, Result<(), HarnessError>>;

    /// Ends the session and terminates its process group. Every open turn is
    /// reported ended before the event channel closes.
    ///
    /// The engine waits for it at most the call deadline and then drops the
    /// session. Nothing cuts a close short, so an interrupt that arrives
    /// meanwhile waits that long at most.
    fn close(&self) -> BoxFuture<'_, ()>;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EnsureThread {
    pub thread: ThreadId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
    /// The kinds of tool the agent may use. An adapter that cannot hold the
    /// agent to them fails the call, and never emulates the limit.
    pub tools: Tools,
    /// The conversation to resume, from an earlier session.
    pub resume: Option<NativeThreadRef>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TurnInput {
    pub thread: ThreadId,
    pub turn: TurnId,
    pub message: UserMessage,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SteerInput {
    pub thread: ThreadId,
    /// The running turn the message joins.
    pub turn: TurnId,
    pub message: UserMessage,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RollbackTarget {
    /// Before the first turn.
    ThreadStart,
    /// The end of this turn.
    Turn(TurnId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ForkThread {
    pub source: ThreadId,
    /// Copy up to the end of this turn, or everything.
    pub up_to: Option<TurnId>,
    pub target: ThreadId,
}

/// Why a session call failed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HarnessError {
    /// The harness lacks this call. Its capabilities already said so.
    Unsupported,
    /// The profile is not signed in. Nothing was started.
    SignInRequired,
    /// Another process holds the native thread. Do not fall back to a new one.
    ThreadInUse,
    /// The harness will not take this message mid-turn. Queue it as the next turn.
    SteerDeclined,
    /// The harness did not confirm the stop in time. Close the session.
    InterruptTimeout,
    /// The process is gone. The thread stays resumable in a new session.
    SessionStopped,
    /// The process could not start, or the protocol broke.
    Failed(String),
}

impl fmt::Display for HarnessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported => f.write_str("the harness does not support this"),
            Self::SignInRequired => f.write_str(
                "the profile is not signed in. Check the configured profile on the daemon host. For a CLI login, sign in with that CLI as the daemon user. For an API provider, check its key file",
            ),
            Self::ThreadInUse => f.write_str("another process holds the native thread"),
            Self::SteerDeclined => f.write_str("the harness declined the message mid-turn"),
            Self::InterruptTimeout => f.write_str("the harness did not confirm the interrupt"),
            Self::SessionStopped => f.write_str("the harness process is gone"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for HarnessError {}
