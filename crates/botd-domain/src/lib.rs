//! Pure domain types and reducers: identifiers, commands, events and read models.
//!
//! Each project and each thread is its own event stream with one writer.
//! The writer loads the stream's state, calls `decide` with a command to get
//! events or a [`Rejection`], has the store commit them, and folds them with
//! `apply`, which reports an event that does not fit as [`Ignored`]. The
//! store's rebuild and every client mirror fold the same events with the
//! same `apply`, through [`ReadModel`].
//!
//! Nothing here does I/O or reads a clock or a random source. Callers mint
//! ids and timestamps.

mod activity;
mod bot;
mod capability;
mod config_change;
mod event;
pub mod federation;
mod hops;
mod id;
mod identity;
mod ignored;
mod memory;
mod name;
mod net;
mod notify;
mod origin;
mod project;
mod read_model;
mod rejection;
mod sessions;
mod task;
mod text;
mod thread;
mod vocab;

pub use activity::{
    ActivityAnswer, ActivityBound, ActivityCursor, ActivityFilter, ActivityOrder, ActivityOrderBy,
    ActivityPhase, ActivityQuery, ActivityRow, ActivitySelect, ActivityTime, BadCursor, BadTime,
    DEFAULT_ROWS, MAX_ROWS, SpanRow, StepKind,
};
pub use bot::{
    Bot, BotCommand, BotEngineCommand, BotEvent, BotStream, Capture, FileAs, Filed, HandOffSpec,
    Handed, HandedFrom, Standing,
};
pub use capability::{
    Capability, Enforcement, Feature, HarnessCapabilities, Steering, ThreadsPerSession,
};
pub use config_change::{CONFIGURE, ConfigChange, ConfigFile, ConfigOutcome};
pub use event::{DecodeError, EVENT_SCHEMA_VERSION, Event, RecordedEvent};
pub use hops::Hops;
pub use id::{
    BotId, CommandId, ContentHash, DecisionId, InboxId, ItemId, LogId, MemoryId, ModelId,
    NativeThreadRef, ParseContentHashError, ParseStreamIdError, ProfileId, ProjectId, RequestId,
    Sequence, StreamId, StreamVersion, TaskId, ThreadId, Timestamp, TurnId,
};
pub use identity::Identity;
pub use ignored::Ignored;
pub use memory::{
    BotName, Memory, MemoryAnswer, MemoryCall, MemoryChange, MemoryExport, MemoryFile,
    MemoryImport, MemoryPage, MemoryQuery, MemoryRefusal, MemoryServerInfo, MemoryServerName, Mind,
    RefusedFile,
};
pub use net::is_loopback_host;
pub use notify::{EventFilter, NotifiedEvent};
pub use origin::{Address, DAEMON_ACCOUNT, DaemonName, DeviceName, MAX_CHAIN, Origin, Via};
pub use project::{Project, ProjectCommand, ProjectEvent, ProjectStream};
pub use read_model::{ApplyOutcome, ReadModel};
pub use rejection::Rejection;
pub use sessions::{
    LIST_SESSIONS, LIST_SESSIONS_LIMIT, MESSAGE_SESSION, MessageAnswer, MessageSession,
    OPEN_SESSIONS_LIMIT, READ_SESSION, ReadAnswer, ReadSession, START_SESSION, STOP_SESSION,
    SessionList, SessionRead, SessionRow, SessionStarted, StartSession, StopAnswer, StopSession,
};
pub use task::{
    JournalKind, JournalLine, MAX_LINKS, MAX_WORKER_DEPTH, MAX_WORKERS, OrderKind, ReportKind,
    Task, TaskLink, TaskOutcome, TaskPhase, TaskReport, Worker,
};
pub use text::{
    APPROVAL_LIMIT, INBOX_LIMIT, LINE_LIMIT, OPTION_LIMIT, QUESTION_LIMIT, SETTING_KEY_LIMIT,
    SETTING_LIMIT, SOUL_LIMIT, TEXT_LIMIT, TITLE_LIMIT, TextField, clip, title_of,
};
pub use thread::{
    APPROVE, Attention, DENY, Decision, DecisionAnswer, DecisionEnd, DecisionKind, DecisionState,
    EngineCommand, FirstTurn, Gate, GatedTool, InboxEntry, InboxState, Item, LastOutcome,
    MAX_OPEN_DECISIONS, MAX_OPTIONS, NativeBinding, Raise, Request, Thread, ThreadCommand,
    ThreadEvent, ThreadState, ThreadStream, Turn, TurnPhase, TurnSettings, Withdraw,
};
pub use vocab::{
    ApprovalAction, Attachment, ClosedStatus, Delta, DeltaChannel, FileChange, FileChangeKind,
    HarnessContent, InboxSource, ItemContent, ItemOutcome, ItemResult, ItemStatus, ModelSelection,
    ObservationGap, PermissionMode, Priming, ProjectSelector, ProviderFeature, Question,
    QuestionAnswer, RequestAnswer, RequestDetails, RequestOption, RequestResolution, ThreadOrigin,
    ThreadRole, ThreadSpec, ToolDecision, ToolKind, Tools, TurnCheckpoint, TurnObservation,
    TurnOutcome, Usage, UserMessage,
};
