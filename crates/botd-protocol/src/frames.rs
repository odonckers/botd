//! Every frame of the protocol, by direction.

use botd_domain::{
    ActivityAnswer, ActivityBound, ActivityQuery, Address, BotCommand, BotId, BotName, CommandId,
    ConfigChange, ConfigOutcome, Delta, DeviceName, HarnessCapabilities, InboxId, ItemId,
    ItemResult, LogId, MemoryAnswer, MemoryCall, Mind, ModelSelection, Origin, PermissionMode,
    ProfileId, ProjectCommand, ProjectId, ProjectSelector, Rejection, Sequence, StreamVersion,
    TaskId, TaskLink, ThreadCommand, ThreadEvent, ThreadId, ThreadStream, Timestamp,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::notify::{NotificationFrame, NotifiedEvent, Presence};
use crate::shell::{ShellEvent, ShellSnapshot, TaskDetail};

/// The id a request and its response or error share. The client picks it
/// and must not reuse one on a connection while its request is open.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct CallId(pub u64);

/// A single sender-side exchange, chosen by the authenticated local owner.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PeerWorkerAction {
    Present,
    Receive,
}

/// A subscription's id on one connection. The client picks it in the
/// subscribe request, so frames for the subscription can arrive before the
/// response does.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SubscriptionId(pub u64);

// ---- Client to server -------------------------------------------------------

/// A frame a client sends.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientFrame {
    Hello(ClientHello),
    Request(RequestFrame),
    Credit(Credit),
    /// Sent when the client has sent nothing else for the hello's
    /// `heartbeat_ms`. A server that hears nothing from a client for three
    /// heartbeat intervals closes the connection.
    Heartbeat,
}

/// The client's first frame. Nothing else is answered before it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ClientHello {
    /// The protocol version the client speaks.
    pub protocol: u32,
    /// The client's name and version, for the server's log.
    pub client: String,
    /// On TCP, the device token of a paired device. The server ignores it
    /// on the local socket and on a bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<DeviceToken>,
    /// On TCP, the proof of a device that is pairing, in place of `token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<PairRequest>,
}

/// A device's token: `bdt_` and 64 lowercase hexadecimal digits. Its
/// `Debug` form hides it, so it never reaches a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
#[schemars(extend("pattern" = "^bdt_[0-9a-f]{64}$"))]
pub struct DeviceToken(pub String);

impl std::fmt::Debug for DeviceToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceToken(…)")
    }
}

/// What a device that is pairing sends in its hello.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct PairRequest {
    /// The client's proof that it knows the code, for the certificate it
    /// saw: see [`crate::pairing::proof`].
    pub proof: String,
    /// The name the device would like, such as its host name. The server
    /// tidies it, and the label of the code wins over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// What the server answers a pairing hello with.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Paired {
    /// The device's name on the server.
    pub device: DeviceName,
    /// The device's token, for every later hello.
    pub token: DeviceToken,
    /// The server's proof that it knows the code, for its own certificate.
    pub proof: String,
}

/// The role a paired device has.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DeviceRole {
    /// Everything.
    Operator,
    /// Read and subscribe.
    Observer,
    /// Scoped directory access. Proposals require a separate grant.
    Guest,
}

impl DeviceRole {
    /// The role a connection of the device has.
    pub const fn role(self) -> Role {
        match self {
            Self::Operator => Role::Operator,
            Self::Observer => Role::Observer,
            Self::Guest => Role::Guest,
        }
    }
}

/// One paired device, as `list_devices` reports it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DeviceInfo {
    /// The device's name, which origins and `revoke_device` use.
    pub device: DeviceName,
    /// What the person called it.
    pub label: String,
    /// The person the device belongs to.
    pub member: Address,
    pub role: DeviceRole,
    pub paired_at: Timestamp,
    /// When it last connected, absent until it first does after pairing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<Timestamp>,
    /// How many of its connections are open now.
    pub connections: u32,
}

/// A one-time pairing code, as `create_pairing_code` answers it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct PairingCode {
    /// The code, in four groups of four joined by `-`.
    pub code: String,
    /// The SHA-256 of the server's certificate, as 64 lowercase hexadecimal
    /// digits.
    pub fingerprint: String,
    /// The addresses the server listens on, as bound.
    pub addresses: Vec<String>,
    /// The role of the device that pairs with it.
    pub role: DeviceRole,
    /// When the code stops working, in milliseconds since the Unix epoch.
    pub expires_at: Timestamp,
    /// A sentence to show the person: what a paired device can do and whom
    /// it is for.
    pub notice: String,
}

/// A request. The server answers it with a `response` or an `error` frame
/// carrying the same id, in any order relative to other requests.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct RequestFrame {
    pub id: CallId,
    pub body: RequestBody,
}

/// The only fields a conditional bot form may submit.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BotSettingEdit {
    SetDescription { value: String },
    ClearDescription,
    SetAvatar { value: String },
    ClearAvatar,
}

/// Supported built-in animations for this server. Never includes the poster.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AvatarSetting {
    pub value: Option<String>,
    pub choices: Vec<String>,
}

/// A projection of the saved file, separate from the running bot.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct BotSettings {
    pub bot: BotId,
    pub revision: String,
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<AvatarSetting>,
    /// Exactly one description operation and one animation operation together.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub atomic_description_avatar: bool,
}

/// A proposed selection, never the bot's saved options.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ModelPreviewChoice {
    Select { model: String },
    Inherit,
    OptionsOnly,
}

/// What a request asks for. Its `method` names it.
///
/// A server answers a request whose method it does not know with an
/// `unknown_method` error under the request's id, and one whose fields do
/// not fit its method with `malformed`, and keeps the connection open.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum RequestBody {
    RevokePeerLink {
        receiver_name: String,
        receiver_issuer: String,
        receiver_key: [u8; 32],
        sender_name: String,
        sender_issuer: String,
        sender_key: [u8; 32],
        enrollment: String,
        revision: u64,
    },
    ReviewPeerWorker {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
        action: PeerWorkerAction,
    },
    ConfirmPeerWorker {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
        action: PeerWorkerAction,
        review: CommandId,
    },
    ReviewPeerRestage {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
    },
    RestagePeerTask {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
        review: CommandId,
    },
    ReviewPeerSend {
        parent: TaskId,
        command: CommandId,
    },
    SendPeerTask {
        parent: TaskId,
        command: CommandId,
        review: CommandId,
    },
    /// Local operator history, with no remote access or action.
    ReadPeerDecision {
        task: TaskId,
    },
    /// Local operator only. No side effects or remote lookup.
    ReviewPeerTask {
        task: TaskId,
    },
    /// Single-use review bound to this connection. Records intent only.
    DecidePeerTask {
        task: TaskId,
        review: CommandId,
        approve: bool,
    },
    ReadBotSettings {
        bot: BotId,
    },
    PreviewBotModel {
        bot: BotId,
        expected_revision: String,
        choice: ModelPreviewChoice,
    },
    SaveBotSettings {
        bot: BotId,
        expected_revision: String,
        edits: Vec<BotSettingEdit>,
    },
    /// Only bots explicitly offered in the authenticated directory.
    ListContacts,
    /// One exact human address on this daemon. Never prefix search.
    ResolveContact {
        address: Address,
    },
    /// Full administrative shell for operators only.
    SubscribeManagement {
        subscription: SubscriptionId,
    },
    /// Starts a subscription. Without `after`, or when the server cannot
    /// resume from it, a snapshot follows; otherwise only the events after
    /// `after` follow. The response says which.
    Subscribe {
        subscription: SubscriptionId,
        target: Target,
        /// The last sequence the client applied on a previous subscription
        /// to the same target, from a server with the same log id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<Sequence>,
    },
    /// Ends a subscription. No frame for it follows the response.
    Unsubscribe {
        subscription: SubscriptionId,
    },
    InspectTurn {
        thread: ThreadId,
    },
    /// Asks what the server is and what it offers. With `project`, the
    /// defaults are the ones a new thread in that project takes.
    DescribeServer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectSelector>,
    },
    /// Sends a command to a thread. A command id the server has seen
    /// returns the first outcome and changes nothing, so a command whose
    /// outcome is unknown is retried with the same id.
    ThreadCommand {
        thread: ThreadId,
        command_id: CommandId,
        command: ThreadCommand,
    },
    /// Sends a command to a project, with the same retry rule.
    ProjectCommand {
        project: ProjectId,
        command_id: CommandId,
        command: ProjectCommand,
    },
    /// Sends a command to a bot, with the same retry rule.
    BotCommand {
        bot: BotId,
        command_id: CommandId,
        command: BotCommand,
    },
    /// Hands a bot work, which the bot files as a task. The task's id comes
    /// from `command_id`, so a retry under the same id files no second task.
    SubmitTask {
        command_id: CommandId,
        /// The work, in the person's words.
        prompt: String,
        /// The bot's name. Absent means the server's default bot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot: Option<BotName>,
        /// Where the work happens. Absent means the bot's home.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectSelector>,
        /// A line to show for the task. Absent means the prompt's first line.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The bot's tasks the new one comes after.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after: Vec<TaskLink>,
    },
    /// Reads one task in full.
    ReadTask {
        task: TaskId,
    },
    /// Hands a bot a loose thought, which the bot files as a note, a subtask
    /// or a task. The capture's id comes from `command_id`, so a retry under
    /// the same id stores no second thought.
    Capture {
        command_id: CommandId,
        /// The thought, in the person's words.
        text: String,
        /// The bot's name. Absent means the server's default bot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bot: Option<BotName>,
        /// Where a task made from the thought runs. Absent means the bot's
        /// home.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectSelector>,
    },
    /// Fetches the output body of a command or tool item, which a thread
    /// snapshot leaves out.
    ItemOutput {
        thread: ThreadId,
        item: ItemId,
    },
    /// Passes a curation call to the memory server as the bot's agent. An
    /// observer may send only the calls that read; an agent none.
    CurateMemory {
        bot: BotName,
        #[serde(default)]
        mind: Mind,
        call: MemoryCall,
    },
    /// Reads the activity log as the connection's role: an operator reads
    /// everything, an agent the rows of its own session or bot.
    QueryActivity {
        query: ActivityQuery,
    },
    /// Deletes the steps recorded before an instant, which is a duration
    /// ago, a date or an RFC 3339 instant. Never deletes an event. An
    /// operator only.
    PruneActivity {
        before: ActivityBound,
    },
    /// Changes a setting, a key of a bot's or preset's file, or a bot's
    /// soul, and answers what changed. An operator's change is made as it
    /// asks. An agent's is checked against its bot's `configure`, and one
    /// that touches access waits in the decision queue for the person.
    /// Setting the same value again changes nothing.
    Configure {
        change: ConfigChange,
    },
    /// Runs one command of `botd` as the bot an agent runs for: `configure`,
    /// `start_session`, `list_sessions`, `read_session`, `message_session` or
    /// `stop_session`, with the arguments the tool takes.
    /// It is an agent's request, answered by the same code the agent tool
    /// endpoint calls, so a command has the rules and the held steps of the
    /// tool.
    AgentCommand {
        tool: String,
        #[serde(default)]
        arguments: serde_json::Value,
    },
    /// Tells the server how this front end is used. An operator only.
    ReportPresence {
        presence: Presence,
        /// The thread the front end shows, if it wants no notification
        /// about that thread.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewing: Option<ThreadId>,
    },
    /// Registers the connection to receive notifications when no front end
    /// is in use. Absent `events` means every event the server notifies
    /// about. An operator only.
    RegisterNotifier {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        events: Option<Vec<NotifiedEvent>>,
    },
    /// Ends the registration. An operator only.
    UnregisterNotifier,
    /// Approve this exact submitted record and model. Local operator only.
    RunProposal {
        reviewed: Box<TaskProposal>,
        model: String,
    },
    /// Release the reviewed answer to the submitting device. Local operator only.
    ReleaseProposal {
        reviewed: Box<TaskProposal>,
    },
    /// Fetch an answer after release. Only the original guest device.
    ReadProposalAnswer {
        command: CommandId,
        bot: BotId,
    },
    /// Reserve one proposal for a currently paired guest. Local operator only.
    GrantProposal {
        command: CommandId,
        device: DeviceName,
        person: String,
        bot: BotId,
    },
    /// Inspect a slot, including any untrusted prompt. Local operator only.
    ReadProposal {
        command: CommandId,
    },
    /// Permanently close a slot. Local operator only.
    RevokeProposal {
        command: CommandId,
    },
    /// Fill a slot as the invited guest. This never starts work.
    ProposeTask {
        command: CommandId,
        bot: BotId,
        prompt: String,
    },
    /// Invites a directory guest. Only the local operator may issue this code.
    CreateGuestCode {
        person: String,
        bots: Vec<BotId>,
        expires_at: Timestamp,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// Makes a one-time code a device pairs with over TCP. `role` defaults
    /// to `[server] default_device_role`. An operator only.
    CreatePairingCode {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<DeviceRole>,
        /// Names the device that pairs with the code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// Lists the paired devices.
    ListDevices,
    /// Forgets a device and closes its open connections. An operator only.
    RevokeDevice {
        device: DeviceName,
    },
}

/// What a subscription follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    /// The summary of everything: projects, thread summaries and the
    /// decision queue. Carries summary changes only, never transcripts.
    Shell,
    /// One thread's transcript window: its latest turns with their items
    /// and requests, then every event of the thread.
    Thread { thread: ThreadId },
}

/// Grants the server leave to send `frames` more ephemeral frames on a
/// subscription. Ephemeral frames without credit are dropped, never queued.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Credit {
    pub subscription: SubscriptionId,
    pub frames: u32,
}

// ---- Server to client -------------------------------------------------------

/// A frame a server sends.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerFrame {
    Hello(ServerHello),
    Response(ResponseFrame),
    Error(ErrorFrame),
    Snapshot(SnapshotFrame),
    Event(EventFrame),
    Delta(DeltaFrame),
    Resync(ResyncFrame),
    /// Something waits on the person, or another event they asked to hear
    /// about happened. Ephemeral: never stored or sequenced.
    Notification(NotificationFrame),
    /// Sent when the server has sent nothing else for the hello's
    /// `heartbeat_ms`. A client that hears nothing for three heartbeat
    /// intervals reconnects.
    Heartbeat,
}

/// The server's answer to the client's hello.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ServerHello {
    /// The protocol version the server speaks, equal to the client's.
    pub protocol: u32,
    /// The name clients show for this server.
    pub server: String,
    /// The id of the server's event log. State a client kept from a log
    /// with another id is discarded.
    pub log_id: LogId,
    /// The highest committed sequence, absent for an empty log. A client
    /// whose cursor is beyond it discards its state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_water: Option<Sequence>,
    /// What this connection may do.
    pub role: Role,
    /// The heartbeat interval in milliseconds. Each side sends a heartbeat
    /// when it has sent nothing else for this long, and closes the
    /// connection when it has heard nothing for three intervals.
    pub heartbeat_ms: u64,
    /// Only in answer to a hello with `pair`: the new device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<Paired>,
}

/// What a connection may do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Everything.
    Operator,
    /// Read and subscribe. Every request that would change state is
    /// refused with `forbidden`.
    Observer,
    /// Scoped directory access. Proposals require a separate grant.
    Guest,
    /// A harness agent the server started, connected on the local socket.
    /// Reads like an observer and can never answer a decision.
    Agent,
    /// A role this build does not know, from a newer server. Treat it as
    /// an observer.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// A request's answer.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ResponseFrame {
    pub id: CallId,
    pub body: ResponseBody,
}

/// An app-bundled animation. Unknown identifiers always use local fallback.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ContactAvatar {
    Orbit,
    Blink,
    Bounce,
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// One authenticated lookup result. Separate from administrative bot summaries.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ContactEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<ContactAvatar>,
    pub id: BotId,
    pub name: BotName,
    #[serde(default)]
    pub standing_thread: Option<ThreadId>,
}

/// One read of a live, plain session. Never replayed.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TurnInspection {
    Observed {
        turn: botd_domain::TurnId,
        observation: botd_domain::TurnObservation,
    },
    Unavailable,
}

/// An owner-reserved slot for one untrusted proposal. Never an execution grant.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskProposal {
    pub command: CommandId,
    pub device: DeviceName,
    pub person: String,
    pub bot: BotId,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub submitted_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<TextRun>,
}

/// An immutable execution claim. No finish time means the outcome may be unknown.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextRun {
    pub model: String,
    pub started_at: Timestamp,
    pub finished_at: Option<Timestamp>,
    pub answer: Option<String>,
    pub released_at: Option<Timestamp>,
}

impl std::fmt::Debug for TextRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextRun")
            .field("started_at", &self.started_at)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for TaskProposal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskProposal")
            .field("command", &self.command)
            .field("bot", &self.bot)
            .finish_non_exhaustive()
    }
}

/// Released proposal content stays private in diagnostic output.
#[derive(Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ReleasedText(pub String);

impl std::fmt::Debug for ReleasedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReleasedText([redacted])")
    }
}

#[test]
fn released_text_is_plain_on_wire_and_private_in_debug() {
    let text = ReleasedText("private".into());
    assert_eq!(serde_json::to_string(&text).unwrap(), r#""private""#);
    assert!(!format!("{text:?}").contains("private"));
}

/// What a request got. Its `kind` matches the request's method.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResponseBody {
    ProposalAnswer {
        command: CommandId,
        bot: BotId,
        #[schemars(with = "String")]
        answer: ReleasedText,
    },
    Proposal {
        proposal: Box<TaskProposal>,
    },
    ProposalReceived {
        command: CommandId,
    },
    PeerLinkRevoked {
        enrollment: String,
        revision: u64,
    },
    PeerSendReview {
        parent: TaskId,
        command: CommandId,
        review: CommandId,
        summary: String,
    },
    PeerWorkerReview {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
        action: PeerWorkerAction,
        review: CommandId,
        #[schemars(with = "String")]
        summary: ReleasedText,
    },
    PeerWorkerPresented {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
    },
    PeerWorkerResult {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
        start: CommandId,
        release: CommandId,
        #[schemars(with = "String")]
        text: ReleasedText,
    },
    PeerRestageAttempted {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
    },
    PeerSent {
        parent: TaskId,
        command: CommandId,
        task: TaskId,
    },
    /// Recorded intent only. The review identifies the decision attempt.
    PeerDecisionStatus {
        task: TaskId,
        review: CommandId,
        approved: bool,
        at: Timestamp,
    },
    PeerTaskReview {
        task: TaskId,
        review: CommandId,
        from: Vec<Address>,
        recipient: Address,
        parent: Option<TaskId>,
        title: String,
        brief: String,
    },
    PeerTaskDecision {
        task: TaskId,
        approved: bool,
    },
    BotSettings {
        settings: BotSettings,
    },
    BotSettingsSaved,
    BotModelImpact {
        bot: BotId,
        replace_thread: bool,
    },
    Contacts {
        entries: Vec<ContactEntry>,
    },
    /// The subscription started. With `resumed`, the events after the
    /// request's `after` follow; otherwise a snapshot follows.
    Subscribed {
        resumed: bool,
    },
    Unsubscribed,
    Server(ServerInfo),
    TurnObservation {
        thread: ThreadId,
        result: TurnInspection,
    },
    /// A thread or project command's outcome.
    Outcome(CommandOutcome),
    /// An item's output. Absent when the thread or item is unknown or the
    /// item has no result yet.
    ItemOutput {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<ItemResult>,
    },
    /// What the memory server answered a `curate_memory` request.
    Memory {
        answer: MemoryAnswer,
    },
    /// What the activity log holds for a `query_activity` request.
    Activity {
        answer: ActivityAnswer,
    },
    /// What a `configure` request did.
    Configured {
        outcome: ConfigOutcome,
    },
    /// What an `agent_command` request did: what the tool answered.
    CommandResult {
        result: serde_json::Value,
    },
    /// How many steps a `prune_activity` request deleted.
    Pruned {
        steps: u64,
    },
    /// The task a `submit_task` request filed, and the bot that took it.
    TaskSubmitted {
        task: TaskId,
        bot: BotId,
    },
    /// What a `read_task` request found.
    Task {
        task: Box<TaskDetail>,
    },
    /// The capture a `capture` request stored, and the bot that took it.
    CaptureStored {
        capture: InboxId,
        bot: BotId,
    },
    /// A `report_presence` request was taken.
    PresenceReported,
    /// A `register_notifier` request was taken.
    NotifierRegistered,
    /// An `unregister_notifier` request was taken.
    NotifierUnregistered,
    /// The code a `create_pairing_code` request made.
    PairingCode(PairingCode),
    /// The paired devices.
    Devices {
        devices: Vec<DeviceInfo>,
    },
    /// A `revoke_device` request forgot the device and closed `closed` of
    /// its connections.
    DeviceRevoked {
        device: DeviceName,
        closed: u32,
    },
}

/// What a command did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum CommandOutcome {
    Accepted {
        /// How many events the command recorded. Zero when it changed nothing.
        events: u64,
        /// The highest committed sequence right after the command, absent
        /// for an empty log. A subscription that has applied this sequence
        /// shows the command's effect.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        through: Option<Sequence>,
    },
    /// The command was refused. The server keeps the refusal, so a retry
    /// under the same id gets it again.
    Rejected { rejection: Rejection },
}

/// The server, as `describe_server` reports it.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ServerInfo {
    pub name: String,
    pub profiles: Vec<ProfileInfo>,
    pub defaults: ThreadDefaults,
    /// The root of the `asks` project on the server's machine. A thread in
    /// a project with this root runs in a folder of its own under it.
    pub asks: String,
    /// The name of the bot a client attaches to when the person names none,
    /// which is the server's `[bots] default`. The server may have no bot of
    /// that name. Absent when the server names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_bot: Option<String>,
}

/// One profile the server can run threads on.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProfileInfo {
    pub profile: ProfileId,
    pub capabilities: HarnessCapabilities,
    /// Absent from a server that does not report them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<ProfileSessions>,
}

/// How many sessions a profile runs, and its cap.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProfileSessions {
    /// How many sessions the profile runs now.
    pub running: u32,
    /// How many it may run at once: `profiles.<profile>.max_sessions`.
    pub max: u32,
}

/// The settings a new thread takes when the client names none.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ThreadDefaults {
    /// Absent when the server has no profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileId>,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
}

/// A request that failed, or, without an id, a connection-level problem.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ErrorFrame {
    /// The failed request's id. Absent for a problem with the connection
    /// itself, after which the server closes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<CallId>,
    pub code: ErrorCode,
    /// A sentence for the user.
    pub message: String,
}

/// Why a request or a connection failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The two sides speak different protocol versions. The message says
    /// which side must update.
    VersionMismatch,
    /// The first frame was not a hello.
    HelloRequired,
    /// The server is still starting. Retry shortly.
    NotReady,
    /// The connection's role does not allow the request.
    Forbidden,
    /// A frame that is not valid JSON or does not fit its type.
    Malformed,
    /// The outcome is unknown. Retry with the same command id.
    Unavailable,
    /// The command id was already used on another stream. Nothing was
    /// written. Send the command again under a new id.
    CommandIdTaken,
    /// The command id is a version 5 UUID, which the server keeps for ids
    /// it derives. Use a version 7 UUID.
    ReservedCommandId,
    /// The thread takes no commands until the server restarts.
    ThreadStopped,
    /// The subscription id is already in use on this connection.
    SubscriptionExists,
    /// No subscription has this id on this connection.
    UnknownSubscription,
    /// The server failed in a way the client cannot fix.
    Internal,
    /// The request's method is one this server does not know. The
    /// connection stays open.
    UnknownMethod,
    /// The answer or snapshot does not fit in one frame.
    TooLarge,
    /// The memory server does not offer the call, by its capabilities.
    Unsupported,
    /// No memory server is configured, or it cannot be reached or did not
    /// answer in time.
    MemoryUnavailable,
    /// An activity filter or statement is not valid. The message says
    /// which, and where.
    InvalidQuery,
    /// The SQL tried to write or to change its role. Nothing ran.
    NotReadOnly,
    /// The query ran past its statement timeout and was cancelled.
    TimedOut,
    /// `submit_task`, `capture` or `bot_command` names a bot the server does
    /// not have. The message lists the bots it has.
    NoSuchBot,
    /// `submit_task` or `capture` named no bot, and the server has no
    /// default bot.
    NoDefaultBot,
    /// `submit_task` or `capture` named a project the server does not know,
    /// or a path that is not a directory on the server's machine.
    ProjectNotFound,
    /// `read_task` named a task the server does not have.
    NoSuchTask,
    /// The activity log cannot be read as the connection's role now: the
    /// database does not let botd make the role's login, or eight
    /// questions from agents are already waiting.
    LogUnavailable,
    /// A `configure` change that does not fit the schema, names a file that
    /// is not there, or would break a rule of the bot files. Nothing was
    /// written. The message says which key and why.
    InvalidConfig,
    /// The form is no longer current. Read again before saving.
    ConfigConflict,
    /// On TCP, the hello carried no token, or one that is unknown or
    /// revoked. Sent after a fixed delay, and the connection closes.
    Unauthenticated,
    /// On TCP, the pairing proof matched no open code. Sent after a fixed
    /// delay, and the connection closes.
    InvalidCode,
    /// `create_pairing_code` on a server with no TCP listener.
    NotListening,
    /// `revoke_device` named a device the server does not have.
    NoSuchDevice,
    /// A code this build does not know, from a newer peer. The message
    /// still says what went wrong.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// A subscription's state at `sequence`. Every event frame that follows
/// on the subscription comes after it.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotFrame {
    pub subscription: SubscriptionId,
    /// The log sequence the snapshot reflects, absent for an empty log.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<Sequence>,
    pub body: SnapshotBody,
}

/// A snapshot's contents, by the subscription's target.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SnapshotBody {
    Shell(ShellSnapshot),
    Thread(Box<ThreadSnapshot>),
}

/// One thread's transcript window at the snapshot's sequence: the thread
/// with its latest turns, their items and requests, folded the way the
/// server folds them. Every turn that is not over is in it. The first
/// turn's `ordinal` says how many earlier turns it leaves out.
///
/// It carries no output bodies: every command result's `output` is empty
/// and every tool result's is null. Fetch one with `item_output`. The
/// events that follow fold into `stream` with the same reducer the server
/// uses, and carry their bodies unless `output_elided` says otherwise.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ThreadSnapshot {
    pub stream: ThreadStream,
}

/// One thread event as the log recorded it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ThreadRecord {
    /// The event's position in its thread's stream, from 1.
    pub version: StreamVersion,
    /// The command that caused it.
    pub command: CommandId,
    pub recorded_at: Timestamp,
    /// Who wrote the event, how it came in and whom it acts for. Absent for
    /// an event written before origins existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// `None` when this build cannot read the event, as one of a kind a
    /// newer server added. The receiver folds it as an event that changed
    /// nothing, so it still takes its version.
    #[serde(default, deserialize_with = "readable")]
    #[schemars(with = "ThreadEvent")]
    pub event: Option<ThreadEvent>,
    /// The event's command or tool output was left out, because the frame
    /// would have been too large: a command's output is empty and a tool's
    /// null. Fetch it with `item_output`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub output_elided: bool,
}

/// A value this build can read, or `None`.
fn readable<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

/// One change on a subscription, at a log sequence.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct EventFrame {
    pub subscription: SubscriptionId,
    /// The log sequence of the event that caused the change.
    pub sequence: Sequence,
    /// The sequence of the previous event frame on this subscription, or
    /// of its snapshot, or the `after` it resumed from; absent when that
    /// snapshot was of an empty log. A client whose last applied sequence
    /// differs has missed an event and subscribes again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Sequence>,
    pub body: EventBody,
}

/// An event's contents, by the subscription's target.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventBody {
    Shell(ShellEvent),
    Thread(Box<ThreadRecord>),
}

/// Streaming output for a thread subscription. Best effort: sent only
/// against credit, never stored, and replaced by the settled item.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DeltaFrame {
    pub subscription: SubscriptionId,
    pub delta: Delta,
}

/// The server ended a subscription the client must take again from a
/// snapshot. No frame for it follows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ResyncFrame {
    pub subscription: SubscriptionId,
    pub reason: ResyncReason,
}

/// Why a subscription must start again.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResyncReason {
    /// The client fell too far behind, and the server stopped buffering
    /// for it.
    Behind,
    /// An event did not fit in a frame. A new snapshot leaves out what did
    /// not fit, or the subscribe request fails with `too_large`.
    TooLarge,
    /// A reason this build does not know, from a newer server. The
    /// subscription must start again all the same.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}
