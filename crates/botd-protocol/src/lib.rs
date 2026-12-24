//! The botd wire protocol: the messages a server and its front ends
//! exchange, their framing and their codec.
//!
//! The protocol needs only an ordered, reliable byte stream. Each frame is
//! a 4-byte big-endian length followed by one JSON object whose `type`
//! field names the message ([`codec`]). A connection starts with a hello
//! from each side ([`ClientHello`], [`ServerHello`]) that fixes the
//! protocol version and tells the client the server's log id and highest
//! committed sequence. Then the client sends requests, each answered by a
//! response or an error with the same id, and the server sends what the
//! client subscribed to: a snapshot at a sequence, then every later event,
//! each carrying its own sequence and the one before it on that
//! subscription. Streaming output travels as ephemeral delta frames, sent
//! only against credits the client granted. Both sides send heartbeats.
//!
//! Within [`PROTOCOL_VERSION`], fields, message types and enum values are
//! only added, and a receiver skips what it does not know:
//!
//! - an unknown field is ignored;
//! - a frame of an unknown `type` is skipped ([`codec::Decoded::Unknown`]);
//! - a request of an unknown `method` is answered with an
//!   [`ErrorCode::UnknownMethod`] error under its id, and the connection
//!   stays open ([`codec::Decoded::BadRequest`]);
//! - an unknown error code, resync reason, role or thread status reads as
//!   `Unknown` (a role as an observer), and a thread role as
//!   [`ThreadRole::Unknown`](botd_domain::ThreadRole::Unknown);
//! - an unknown shell change folds as nothing ([`ShellChange::Unknown`]);
//! - a thread event this build cannot read takes its version and changes
//!   nothing ([`ThreadRecord::event`] is `None`).
//!
//! [`schema`] generates the JSON Schema of every frame from these types; the
//! checked-in copy under `schema/` is the published one.

pub mod codec;
pub mod discovery;
mod frames;
mod notify;
pub mod pairing;
pub mod schema;
mod shell;

pub use botd_domain::{
    ActivityAnswer, ActivityBound, ActivityCursor, ActivityFilter, ActivityOrder, ActivityOrderBy,
    ActivityPhase, ActivityQuery, ActivityRow, ActivitySelect, ActivityTime, Address, DeviceName,
    Origin, ProjectSelector, SpanRow, Via,
};
pub use frames::{
    AvatarSetting, BotSettingEdit, BotSettings, CallId, ClientFrame, ClientHello, CommandOutcome,
    ContactAvatar, ContactEntry, Credit, DeltaFrame, DeviceInfo, DeviceRole, DeviceToken,
    ErrorCode, ErrorFrame, EventBody, EventFrame, ModelPreviewChoice, PairRequest, Paired,
    PairingCode, PeerWorkerAction, ProfileInfo, ProfileSessions, ReleasedText, RequestBody,
    RequestFrame, ResponseBody, ResponseFrame, ResyncFrame, ResyncReason, Role, ServerFrame,
    ServerHello, ServerInfo, SnapshotBody, SnapshotFrame, SubscriptionId, Target, TaskProposal,
    TextRun, ThreadDefaults, ThreadRecord, ThreadSnapshot, TurnInspection,
};
pub use notify::{Ask, Notification, NotificationFrame, NotifiedEvent, Presence};
pub use shell::{
    AgentDecision, BotSummary, Decision, JournalEntry, JournalKind, ProjectSummary, ShellChange,
    ShellEvent, ShellSnapshot, TaskDetail, TaskResult, TaskSummary, ThreadStatus, ThreadSummary,
};

/// The protocol version this build speaks. A peer on another version is
/// refused in the hello exchange with [`ErrorCode::VersionMismatch`].
pub const PROTOCOL_VERSION: u32 = 1;

/// The largest frame either side accepts, in bytes of JSON.
pub const MAX_FRAME: u32 = 16 * 1024 * 1024;
