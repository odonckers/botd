//! The client runtime: connects to a botd server, keeps a mirror of each
//! subscription in step with it, and sends commands. It has no user
//! interface, so every front end can build on it.
//!
//! [`Client::connect`] opens the first [`Route`] that answers: the local
//! socket, starting a server first when none answers and
//! [`ConnectOptions::autostart`] says how, or a bridge command such as
//! `ssh nas botd bridge` that reaches a server on another machine. The connection
//! then lives in a background task that reconnects with capped, jittered
//! backoff when the stream drops or goes silent, and resubscribes every
//! open [`Subscription`] with its mirror's cursor. A mirror is a snapshot
//! folded with every later event in order; on a gap, a resync, a changed
//! log id or a cursor past the server's log, it is discarded and taken
//! again from a snapshot. While disconnected a view stays readable and is
//! marked [`SyncState::Stale`].
//!
//! Commands are never resent on reconnect. A command whose connection
//! dropped before its answer is [`CommandError::OutcomeUnknown`] and is
//! retried with the same command id. A peer review decision is single-use
//! and must instead be reconciled with the daemon.

mod agent;
mod autostart;
mod contacts;
mod credentials;
mod host;
mod mirror;
mod notify;
mod peer;
mod proposals;
mod route;
mod session;
mod tasks;
mod tcp;

use std::collections::HashMap;
use std::fmt;

use std::time::Duration;

use botd_domain::{
    BotId, BotName, CommandId, ConfigChange, ConfigOutcome, ItemId, ItemResult, LogId,
    MemoryAnswer, MemoryCall, Mind, ProjectCommand, ProjectId, ProjectSelector, Sequence,
    ThreadCommand, ThreadId, Timestamp,
};
use botd_protocol::Notification;
use botd_protocol::codec::{self, Decoded};
use botd_protocol::{
    ActivityAnswer, ActivityBound, ActivityQuery, CallId, ClientFrame, ClientHello, CommandOutcome,
    Credit, DeltaFrame, DeviceInfo, DeviceName, DeviceRole, DeviceToken, ErrorCode, ErrorFrame,
    EventBody, EventFrame, PROTOCOL_VERSION, PairingCode, RequestBody, RequestFrame, ResponseBody,
    Role, ServerFrame, ServerHello, ServerInfo, SnapshotBody, SnapshotFrame, SubscriptionId,
    Target,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::{Instant, timeout};

pub use autostart::AutoStart;
pub use contacts::{Contact, ContactError, ContactKey};
pub use credentials::{Credential, Credentials};
pub use host::{Host, HostError, LOCAL};
pub use mirror::{Mirror, ShellMirror, Streaming, SyncState, ThreadMirror, View};
pub use peer::{
    PeerDecisionStatus, PeerRevocation, PeerSend, PeerSendReview, PeerTaskDetails, PeerTaskReview,
    PeerWorkerOutcome, PeerWorkerReview,
};
pub use proposals::ProposalReview;
use route::Stream;
pub use route::{Route, open_socket};
pub use session::SessionModel;
pub use tasks::{NewCapture, NewTask};
pub use tcp::{CertificateChanged, PairedHost, TcpRoute, pair};
/// The domain and protocol types this crate's API takes and returns.
pub use {botd_domain as domain, botd_protocol as protocol};

/// How long the client waits for the server's hello.
const HELLO: Duration = Duration::from_secs(30);
/// The longest pause between reconnect attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Delta credit granted per thread subscription, topped up at half.
const CREDIT: u32 = 256;

/// Where and how to connect.
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    /// The routes to try, in order. The first whose server says hello is
    /// used, on every reconnect too.
    pub routes: Vec<Route>,
    /// How to start a server when none answers on a socket route. `None`
    /// turns auto-start off.
    pub autostart: Option<AutoStart>,
    /// The client's name and version, for the server's log.
    pub name: String,
}

/// Why a connection could not be made.
#[derive(Debug)]
pub enum ConnectError {
    /// No route reached a server, and none could be started. `reason`
    /// says what each route ran into.
    Unreachable { reason: String },
    /// The server refused the connection.
    Refused { code: ErrorCode, message: String },
    /// A TCP server presented a certificate other than the one pinned when
    /// this client paired with it. Nothing was sent to it, and the client
    /// stops trying until the person pairs again.
    CertificateChanged(tcp::CertificateChanged),
    /// A TCP server did not take this device's token: the device was
    /// revoked. The client stops trying until the person pairs again.
    AuthFailed { message: String },
    /// Pairing failed. The message says why.
    PairingFailed { message: String },
}

impl ConnectError {
    /// Whether trying again cannot help until the person pairs again.
    pub const fn needs_pairing(&self) -> bool {
        matches!(self, Self::CertificateChanged(_) | Self::AuthFailed { .. })
    }
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable { reason } => write!(f, "no botd server answered: {reason}"),
            Self::Refused { message, .. } => {
                write!(f, "the server refused the connection: {message}")
            }
            Self::CertificateChanged(changed) => changed.fmt(f),
            Self::AuthFailed { message } => write!(
                f,
                "the server did not take this device's token: {message}. Pair again with `botd host add`"
            ),
            Self::PairingFailed { message } => write!(f, "pairing failed: {message}"),
        }
    }
}

impl std::error::Error for ConnectError {}

/// Why a request got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// Not connected, so nothing was sent.
    NotConnected,
    /// The connection dropped after the request was sent. Retry a command
    /// with the same id.
    OutcomeUnknown,
    /// This snapshot cannot be submitted as a combined edit. Nothing was sent.
    UnsupportedBatch,
    /// The server answered with an error.
    Server { code: ErrorCode, message: String },
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConnected => f.write_str("not connected to the server; nothing was sent"),
            Self::OutcomeUnknown => f.write_str(
                "the connection dropped before the server answered; retry with the same command id",
            ),
            Self::UnsupportedBatch => f.write_str(
                "This server cannot save description and animation together. Nothing was sent.",
            ),
            Self::Server { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for CommandError {}

/// The connection's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Connected {
        server: String,
        log_id: LogId,
        role: Role,
    },
    /// Waiting before the next attempt, after `reason`.
    Disconnected {
        reason: String,
    },
}

/// A handle to a server connection. Cloning shares it; the connection
/// closes when every clone and every subscription is dropped.
#[derive(Clone)]
pub struct Client {
    local_routes_only: bool,
    single_socket: bool,
    contact_pin: Option<botd_protocol::pairing::Fingerprint>,
    commands: mpsc::UnboundedSender<Cmd>,
    status: watch::Receiver<Status>,
    notices: broadcast::Sender<Notification>,
}

/// A live subscription. Its view updates as events arrive; dropping it
/// ends the subscription.
pub struct Subscription<M> {
    view: watch::Receiver<View<M>>,
    key: u64,
    commands: mpsc::UnboundedSender<Cmd>,
}

impl<M> Subscription<M> {
    /// The current view. Do not hold it across an await.
    pub fn view(&self) -> watch::Ref<'_, View<M>> {
        self.view.borrow()
    }

    /// Waits until the view changes. `Err` once the client is gone.
    pub async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.view.changed().await
    }

    /// Waits until `ready` holds for the view, and returns it.
    pub async fn wait_for(
        &mut self,
        ready: impl FnMut(&View<M>) -> bool,
    ) -> Result<watch::Ref<'_, View<M>>, watch::error::RecvError> {
        self.view.wait_for(ready).await
    }
}

impl<M: Mirror> Subscription<M> {
    /// Waits until the mirror has folded `sequence`, such as a command's
    /// [`CommandOutcome::Accepted::through`].
    pub async fn reached(
        &mut self,
        sequence: Option<Sequence>,
    ) -> Result<(), watch::error::RecvError> {
        self.view
            .wait_for(|v| {
                v.sync == SyncState::Live
                    && v.mirror.as_ref().is_some_and(|m| m.sequence() >= sequence)
            })
            .await
            .map(drop)
    }
}

impl<M> Drop for Subscription<M> {
    fn drop(&mut self) {
        let _ = self.commands.send(Cmd::Unsubscribe(self.key));
    }
}

/// A new command id: a version 7 UUID, which orders by time and is never
/// one the server derives.
pub fn command_id() -> CommandId {
    CommandId::from_uuid(uuid::Uuid::now_v7())
}

impl Client {
    /// Connects, starting a local server if none answers and auto-start is
    /// on, and keeps the connection up in the background from then on.
    pub async fn connect(options: ConnectOptions) -> Result<Self, ConnectError> {
        let opened = open(&options, true).await?;
        let hello = &opened.1;
        let (status_tx, status) = watch::channel(Status::Connected {
            server: hello.server.clone(),
            log_id: hello.log_id,
            role: hello.role,
        });
        let single_socket = matches!(options.routes.as_slice(), [Route::Socket(_)]);
        let local_routes_only = options.routes.iter().all(|r| !matches!(r, Route::Tcp(_)));
        let (commands, inbox) = mpsc::unbounded_channel();
        let contact_pin = contacts::binding(&options.routes);
        let (notices, _) = broadcast::channel(notify::BACKLOG);
        tokio::spawn(run(options, opened, status_tx, inbox, notices.clone()));
        Ok(Self {
            local_routes_only,
            single_socket,
            contact_pin,
            commands,
            status,
            notices,
        })
    }

    /// The current authenticated role. A disconnected client has no authority.
    pub fn role(&self) -> Role {
        match *self.status.borrow() {
            Status::Connected { role, .. } => role,
            Status::Connecting | Status::Disconnected { .. } => Role::Unknown,
        }
    }

    /// What the connection's state is, as it changes.
    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    /// Follows the shell: projects, thread summaries and the decision queue.
    pub fn subscribe_shell(&self) -> Subscription<ShellMirror> {
        self.subscribe(Kind::Shell, Views::Shell)
    }

    /// Operator-only inventory for task and decision administration.
    /// Never use this subscription to search for contacts.
    pub fn subscribe_management(&self) -> Subscription<ShellMirror> {
        if self.management_shell() {
            return self.subscribe_shell();
        }
        self.subscribe(Kind::Management, Views::Shell)
    }

    /// Follows one thread's stream.
    pub fn subscribe_thread(&self, thread: ThreadId) -> Subscription<ThreadMirror> {
        self.subscribe(Kind::Thread(thread), Views::Thread)
    }

    fn subscribe<M>(
        &self,
        kind: Kind,
        views: impl FnOnce(watch::Sender<View<M>>) -> Views,
    ) -> Subscription<M> {
        let (tx, view) = watch::channel(View::default());
        let key = KEYS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = self.commands.send(Cmd::Subscribe {
            key,
            kind,
            views: views(tx),
        });
        Subscription {
            view,
            key,
            commands: self.commands.clone(),
        }
    }

    /// A single live read. Discard on turn change or disconnect.
    pub async fn inspect_turn(
        &self,
        thread: ThreadId,
    ) -> Result<protocol::TurnInspection, CommandError> {
        match self.request(RequestBody::InspectTurn { thread }).await {
            Ok(ResponseBody::TurnObservation { thread: id, result }) if id == thread => Ok(result),
            Ok(_) => Err(CommandError::Server {
                code: ErrorCode::Internal,
                message: "mismatched turn inspection".to_owned(),
            }),
            Err(CommandError::Server {
                code: ErrorCode::UnknownMethod,
                ..
            }) => Ok(protocol::TurnInspection::Unavailable),
            Err(CommandError::Server { code, .. }) => Err(CommandError::Server {
                code,
                message: "turn inspection failed".to_owned(),
            }),
            Err(error) => Err(error),
        }
    }

    pub async fn describe_server(&self) -> Result<ServerInfo, CommandError> {
        self.describe_server_for(None).await
    }

    /// Asks what the server is, with the defaults a new thread in `project`
    /// takes. A server that does not know the field answers its global
    /// defaults.
    pub async fn describe_server_for(
        &self,
        project: Option<ProjectSelector>,
    ) -> Result<ServerInfo, CommandError> {
        match self
            .request(RequestBody::DescribeServer { project })
            .await?
        {
            ResponseBody::Server(info) => Ok(info),
            other => Err(unexpected(&other)),
        }
    }

    /// Sends a thread command under `id`. Mint ids with [`command_id`] and
    /// retry under the same one.
    pub async fn thread_command(
        &self,
        thread: ThreadId,
        id: CommandId,
        command: ThreadCommand,
    ) -> Result<CommandOutcome, CommandError> {
        let body = RequestBody::ThreadCommand {
            thread,
            command_id: id,
            command,
        };
        outcome(self.request(body).await?)
    }

    /// Sends a project command under `id`, with the same retry rule.
    pub async fn project_command(
        &self,
        project: ProjectId,
        id: CommandId,
        command: ProjectCommand,
    ) -> Result<CommandOutcome, CommandError> {
        let body = RequestBody::ProjectCommand {
            project,
            command_id: id,
            command,
        };
        outcome(self.request(body).await?)
    }

    /// Fetches the output body of a command or tool item, which a thread
    /// snapshot leaves out. `None` when the server knows no such item or
    /// it has no result yet.
    pub async fn item_output(
        &self,
        thread: ThreadId,
        item: ItemId,
    ) -> Result<Option<ItemResult>, CommandError> {
        match self
            .request(RequestBody::ItemOutput { thread, item })
            .await?
        {
            ResponseBody::ItemOutput { result } => Ok(result),
            other => Err(unexpected(&other)),
        }
    }

    /// Passes a curation call to the server's memory server as `bot`. A
    /// refusal from the memory server is the answer [`MemoryAnswer::Refused`].
    pub async fn curate_memory(
        &self,
        bot: BotName,
        mind: Mind,
        call: MemoryCall,
    ) -> Result<MemoryAnswer, CommandError> {
        match self
            .request(RequestBody::CurateMemory { bot, mind, call })
            .await?
        {
            ResponseBody::Memory { answer } => Ok(answer),
            other => Err(unexpected(&other)),
        }
    }

    /// Asks the server's activity log a question, as the connection's role
    /// allows: the operator reads everything, and an agent only its own
    /// session. A statement the server refuses is an error with its code
    /// (`not_read_only`, `timed_out`, `invalid_query`, `log_unavailable`).
    pub async fn query_activity(
        &self,
        query: ActivityQuery,
    ) -> Result<ActivityAnswer, CommandError> {
        match self.request(RequestBody::QueryActivity { query }).await? {
            ResponseBody::Activity { answer } => Ok(answer),
            other => Err(unexpected(&other)),
        }
    }

    /// Deletes the steps recorded before `before`, a duration ago, a date or
    /// an RFC 3339 instant, and returns how many. Only an operator may. It
    /// never deletes an event.
    pub async fn prune_activity(&self, before: ActivityBound) -> Result<u64, CommandError> {
        match self.request(RequestBody::PruneActivity { before }).await? {
            ResponseBody::Pruned { steps } => Ok(steps),
            other => Err(unexpected(&other)),
        }
    }

    /// Changes a setting, a key of a bot's or preset's file, or a bot's soul,
    /// as the person asks. Only an operator may; an agent runs the
    /// `configure` command with [`Client::command`]. A refusal is an error
    /// whose message says why.
    pub async fn configure(&self, change: ConfigChange) -> Result<ConfigOutcome, CommandError> {
        match self.request(RequestBody::Configure { change }).await? {
            ResponseBody::Configured { outcome } => Ok(outcome),
            other => Err(unexpected(&other)),
        }
    }

    /// Probe the installed daemon. `UnknownMethod` leaves the form disabled.
    pub async fn read_bot_settings(
        &self,
        bot: botd_domain::BotId,
    ) -> Result<botd_protocol::BotSettings, CommandError> {
        match self.request(RequestBody::ReadBotSettings { bot }).await? {
            ResponseBody::BotSettings { settings }
                if settings.bot == bot && !settings.revision.is_empty() =>
            {
                Ok(settings)
            }
            other => Err(unexpected(&other)),
        }
    }

    /// Predict thread replacement only. A successful preview neither verifies
    /// provider support nor allows a save. Discard on any change to the draft.
    pub async fn preview_bot_model(
        &self,
        form: &botd_protocol::BotSettings,
        choice: botd_protocol::ModelPreviewChoice,
    ) -> Result<bool, CommandError> {
        match self
            .request(RequestBody::PreviewBotModel {
                bot: form.bot,
                expected_revision: form.revision.clone(),
                choice,
            })
            .await?
        {
            ResponseBody::BotModelImpact {
                bot,
                replace_thread,
            } if bot == form.bot => Ok(replace_thread),
            other => Err(unexpected(&other)),
        }
    }

    /// Submit once. Refresh after a conflict, disconnect or successful save.
    pub async fn save_bot_settings(
        &self,
        form: &botd_protocol::BotSettings,
        edits: Vec<botd_protocol::BotSettingEdit>,
    ) -> Result<(), CommandError> {
        if edits.len() > 1 && (!form.atomic_description_avatar || form.avatar.is_none()) {
            return Err(CommandError::UnsupportedBatch);
        }
        match self
            .request(RequestBody::SaveBotSettings {
                bot: form.bot,
                expected_revision: form.revision.clone(),
                edits,
            })
            .await?
        {
            ResponseBody::BotSettingsSaved => Ok(()),
            other => Err(unexpected(&other)),
        }
    }

    /// Makes a one-time code a device pairs with over TCP. Only an operator
    /// may, on a server with a TCP listener.
    pub async fn create_pairing_code(
        &self,
        role: Option<DeviceRole>,
        label: Option<String>,
    ) -> Result<PairingCode, CommandError> {
        if role == Some(DeviceRole::Guest) {
            return Err(invalid_invitation());
        }
        match self
            .request(RequestBody::CreatePairingCode { role, label })
            .await?
        {
            ResponseBody::PairingCode(code)
                if code.role != DeviceRole::Guest
                    && role.is_none_or(|requested| requested == code.role) =>
            {
                Ok(code)
            }
            _ => Err(invalid_invitation()),
        }
    }

    /// Issue a directory-only invitation for an independently verified person.
    /// The access deadline is exclusive and separate from the code lifetime.
    pub async fn create_guest_code(
        &self,
        person: uuid::Uuid,
        bots: Vec<BotId>,
        expires_at: Timestamp,
        label: Option<String>,
    ) -> Result<PairingCode, CommandError> {
        let connection = self.owner_socket()?;

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_millis()).ok())
            .ok_or_else(invalid_invitation)?;
        if !proposals::stable(person)
            || !(1..=64).contains(&bots.len())
            || expires_at.0 <= now
            || bots.iter().enumerate().any(|(i, bot)| {
                !proposals::stable(bot.as_uuid())
                    || bot.as_uuid() == person
                    || bots[..i].contains(bot)
            })
        {
            return Err(invalid_invitation());
        }
        let body = RequestBody::CreateGuestCode {
            person: person.to_string(),
            bots,
            expires_at,
            label,
        };
        match self.request_on(body, connection).await? {
            ResponseBody::PairingCode(code)
                if code.role == DeviceRole::Guest
                    && code.expires_at <= expires_at
                    && code.expires_at.0 > now =>
            {
                Ok(code)
            }
            _ => Err(invalid_invitation()),
        }
    }

    /// The devices paired with the server over TCP.
    pub async fn list_devices(&self) -> Result<Vec<DeviceInfo>, CommandError> {
        match self.request(RequestBody::ListDevices).await? {
            ResponseBody::Devices { devices } => Ok(devices),
            other => Err(unexpected(&other)),
        }
    }

    /// Forgets a paired device and closes its connections, answering how
    /// many. Only an operator may.
    pub async fn revoke_device(&self, device: DeviceName) -> Result<u32, CommandError> {
        match self.request(RequestBody::RevokeDevice { device }).await? {
            ResponseBody::DeviceRevoked { closed, .. } => Ok(closed),
            other => Err(unexpected(&other)),
        }
    }

    pub(crate) async fn request(&self, body: RequestBody) -> Result<ResponseBody, CommandError> {
        let mut connection = self.status.clone();
        if !matches!(*connection.borrow_and_update(), Status::Connected { .. }) {
            return Err(CommandError::NotConnected);
        }
        self.request_on(body, connection).await
    }

    async fn request_on(
        &self,
        body: RequestBody,
        connection: watch::Receiver<Status>,
    ) -> Result<ResponseBody, CommandError> {
        let (reply, rx) = oneshot::channel();
        self.commands
            .send(Cmd::Request {
                body,
                reply,
                connection,
            })
            .map_err(|_| CommandError::NotConnected)?;
        rx.await.map_err(|_| CommandError::OutcomeUnknown)?
    }
}

fn outcome(body: ResponseBody) -> Result<CommandOutcome, CommandError> {
    match body {
        ResponseBody::Outcome(outcome) => Ok(outcome),
        other => Err(unexpected(&other)),
    }
}

fn invalid_invitation() -> CommandError {
    CommandError::Server {
        code: ErrorCode::Malformed,
        message: "invalid invitation. Guests require a distinct person, 1 to 64 unique bot UUIDs (version 4 or 7) and a future expiry.".into(),
    }
}

fn unexpected(body: &ResponseBody) -> CommandError {
    CommandError::Server {
        code: ErrorCode::Internal,
        message: match body {
            ResponseBody::PairingCode(_) => "unexpected pairing response".into(),
            ResponseBody::Proposal { .. } | ResponseBody::ProposalAnswer { .. } => {
                "unexpected private proposal".into()
            }
            ResponseBody::PeerTaskReview { .. } | ResponseBody::PeerSendReview { .. } => {
                "unexpected private peer review".into()
            }
            _ => format!("the server answered with an unexpected response: {body:?}"),
        },
    }
}

static KEYS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

// ---- The connection task ----------------------------------------------------

enum Cmd {
    Request {
        connection: watch::Receiver<Status>,
        body: RequestBody,
        reply: oneshot::Sender<Result<ResponseBody, CommandError>>,
    },
    Subscribe {
        key: u64,
        kind: Kind,
        views: Views,
    },
    Unsubscribe(u64),
    /// Something the front end says about itself.
    Tell(notify::Tell, watch::Receiver<Status>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Shell,
    Management,
    Thread(ThreadId),
}

enum Views {
    Shell(watch::Sender<View<ShellMirror>>),
    Thread(watch::Sender<View<ThreadMirror>>),
}

impl Views {
    fn set_sync(&self, sync: SyncState) {
        match self {
            Self::Shell(tx) => tx.send_modify(|v| v.sync = sync),
            Self::Thread(tx) => tx.send_modify(|v| v.sync = sync),
        }
    }

    fn fail(&self, message: String) {
        let sync = SyncState::Failed(message);
        match self {
            Self::Shell(tx) => tx.send_modify(|v| *v = View { sync, mirror: None }),
            Self::Thread(tx) => tx.send_modify(|v| *v = View { sync, mirror: None }),
        }
    }

    fn clear(&self) {
        match self {
            Self::Shell(tx) => tx.send_modify(|v| v.mirror = None),
            Self::Thread(tx) => tx.send_modify(|v| v.mirror = None),
        }
    }

    fn sequence(&self) -> Option<Sequence> {
        match self {
            Self::Shell(tx) => tx.borrow().mirror.as_ref().and_then(Mirror::sequence),
            Self::Thread(tx) => tx.borrow().mirror.as_ref().and_then(Mirror::sequence),
        }
    }

    fn has_mirror(&self) -> bool {
        match self {
            Self::Shell(tx) => tx.borrow().mirror.is_some(),
            Self::Thread(tx) => tx.borrow().mirror.is_some(),
        }
    }

    fn is_closed(&self) -> bool {
        match self {
            Self::Shell(tx) => tx.is_closed(),
            Self::Thread(tx) => tx.is_closed(),
        }
    }
}

/// One subscription the client keeps, across connections.
struct Sub {
    kind: Kind,
    views: Views,
    /// Its id on the current connection.
    wire: Option<SubscriptionId>,
    /// Deltas received since credit was last granted.
    spent: u32,
}

type Opened = (Box<dyn Stream>, ServerHello, usize);

/// Opens the first route whose server says hello, starting a local server
/// when allowed.
async fn open(options: &ConnectOptions, may_start: bool) -> Result<Opened, ConnectError> {
    let autostart = options.autostart.as_ref().filter(|_| may_start);
    let mut reasons = Vec::new();
    for (index, route) in options.routes.iter().enumerate() {
        match hello(route, autostart, &options.name).await {
            Ok((stream, hello)) => return Ok((stream, hello, index)),
            Err(Failed::Refused(e)) => return Err(e),
            Err(Failed::Unreachable(reason)) => reasons.push(format!("{route}: {reason}")),
        }
    }
    if reasons.is_empty() {
        reasons.push("no routes to try".to_owned());
    }
    Err(ConnectError::Unreachable {
        reason: reasons.join("; "),
    })
}

enum Failed {
    Unreachable(String),
    Refused(ConnectError),
}

/// Opens one route and says hello on it.
async fn hello(
    route: &Route,
    autostart: Option<&AutoStart>,
    name: &str,
) -> Result<(Box<dyn Stream>, ServerHello), Failed> {
    let route::Opened { stream, stderr } =
        route
            .open(autostart)
            .await
            .map_err(|e| match tcp::certificate_changed(&e) {
                Some(changed) => Failed::Refused(ConnectError::CertificateChanged(changed)),
                None => Failed::Unreachable(e.to_string()),
            })?;
    let token = match route {
        Route::Tcp(tcp) => Some(tcp.token.clone()),
        Route::Socket(_) | Route::Bridge(_) => None,
    };
    match say_hello(stream, name, token).await {
        Err(Failed::Unreachable(reason)) => {
            // What a bridge command said is often why it failed. The stream
            // is gone by now, so the command was killed and its standard
            // error ends.
            let said = match stderr {
                Some(stderr) => stderr.said().await,
                None => String::new(),
            };
            Err(Failed::Unreachable(if said.is_empty() {
                reason
            } else {
                format!("{reason} ({said})")
            }))
        }
        other => other,
    }
}

async fn say_hello(
    mut stream: Box<dyn Stream>,
    name: &str,
    token: Option<DeviceToken>,
) -> Result<(Box<dyn Stream>, ServerHello), Failed> {
    let unreachable = Failed::Unreachable;
    let hello = ClientFrame::Hello(ClientHello {
        protocol: PROTOCOL_VERSION,
        client: name.to_owned(),
        token,
        pair: None,
    });
    if let Err(e) = codec::write(&mut stream, &hello).await {
        return Err(unreachable(e.to_string()));
    }
    loop {
        let frame = match timeout(HELLO, codec::read::<ServerFrame>(&mut stream)).await {
            Err(_) => return Err(unreachable("the server did not answer hello".to_owned())),
            Ok(Err(e)) => return Err(unreachable(e.to_string())),
            Ok(Ok(frame)) => frame,
        };
        match frame {
            Some(Decoded::Frame(ServerFrame::Hello(hello))) => return Ok((stream, hello)),
            Some(Decoded::Frame(ServerFrame::Error(e))) if e.code == ErrorCode::Unauthenticated => {
                return Err(Failed::Refused(ConnectError::AuthFailed {
                    message: e.message,
                }));
            }
            Some(Decoded::Frame(ServerFrame::Error(e))) => {
                return Err(Failed::Refused(ConnectError::Refused {
                    code: e.code,
                    message: e.message,
                }));
            }
            Some(_) => {}
            None => return Err(unreachable("the server closed the connection".to_owned())),
        }
    }
}

struct Conn {
    subs: HashMap<u64, Sub>,
    pending: HashMap<CallId, Pending>,
    next_call: u64,
    next_wire: u64,
    scope: Option<(usize, String, LogId, Role)>,
    /// What the front end last said about itself, said again on a new
    /// connection.
    told: notify::Told,
    notices: broadcast::Sender<Notification>,
}

enum Pending {
    Request(oneshot::Sender<Result<ResponseBody, CommandError>>),
    Subscribe(u64, SubscriptionId),
    Ignore,
}

async fn run(
    options: ConnectOptions,
    opened: Opened,
    status: watch::Sender<Status>,
    mut inbox: mpsc::UnboundedReceiver<Cmd>,
    notices: broadcast::Sender<Notification>,
) {
    let mut conn = Conn {
        subs: HashMap::new(),
        pending: HashMap::new(),
        next_call: 0,
        next_wire: 0,
        scope: None,
        told: notify::Told::default(),
        notices,
    };
    let mut next = Some(opened);
    let mut failures: u32 = 0;
    loop {
        let reason = if let Some((stream, hello, route)) = next.take() {
            conn.prepare(route, &hello);
            status.send_if_modified(|current| {
                let next = Status::Connected {
                    server: hello.server.clone(),
                    log_id: hello.log_id,
                    role: hello.role,
                };
                let changed = *current != next;
                *current = next;
                changed
            });
            let since = Instant::now();
            let ended = conn.serve(stream, &hello, &mut inbox).await;
            // Only a connection that held counts as a success, so a server
            // that drops every connection at once still gets backed off.
            if since.elapsed() >= heartbeat(&hello) {
                failures = 0;
            }
            match ended {
                Ended::ClientGone => return,
                Ended::Dropped(reason) => reason,
            }
        } else {
            let _ = status.send(Status::Connecting);
            match open(&options, true).await {
                Ok(opened) => {
                    next = Some(opened);
                    continue;
                }
                // Trying again cannot help: say so, and answer every
                // command as offline until the front end goes.
                Err(e) if e.needs_pairing() => {
                    conn.invalidate();
                    let _ = status.send(Status::Disconnected {
                        reason: e.to_string(),
                    });
                    while let Some(cmd) = inbox.recv().await {
                        conn.offline(cmd);
                    }
                    return;
                }
                Err(e @ ConnectError::Refused { .. }) => {
                    conn.invalidate();
                    e.to_string()
                }
                Err(e) => e.to_string(),
            }
        };
        conn.disconnected();
        let _ = status.send(Status::Disconnected { reason });
        failures = failures.saturating_add(1);
        // Answer what arrives while waiting, so nothing blocks on a dead link.
        let pause = backoff(failures);
        let until = Instant::now() + pause;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(until) => break,
                cmd = inbox.recv() => match cmd {
                    Some(cmd) => conn.offline(cmd),
                    None => return,
                },
            }
        }
    }
}

/// The heartbeat interval the server announced, at least a millisecond.
fn heartbeat(hello: &ServerHello) -> Duration {
    Duration::from_millis(hello.heartbeat_ms.max(1))
}

/// A capped exponential pause with jitter, from the clock's low bits.
fn backoff(failures: u32) -> Duration {
    let base = Duration::from_millis(100) * 2u32.saturating_pow(failures.min(6));
    let capped = base.min(MAX_BACKOFF);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    capped / 2 + capped.mul_f64(f64::from(nanos % 1000) / 2000.0)
}

enum Ended {
    ClientGone,
    Dropped(String),
}

impl Conn {
    fn call(&mut self) -> CallId {
        self.next_call += 1;
        CallId(self.next_call)
    }

    fn offline(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Request { reply, .. } => {
                let _ = reply.send(Err(CommandError::NotConnected));
            }
            Cmd::Subscribe { key, kind, views } => {
                if views.is_closed() {
                    return;
                }
                views.set_sync(SyncState::Stale);
                self.subs.insert(
                    key,
                    Sub {
                        kind,
                        views,
                        wire: None,
                        spent: 0,
                    },
                );
            }
            Cmd::Unsubscribe(key) => {
                self.subs.remove(&key);
            }
            Cmd::Tell(notify::Tell::Unregister, _) => {
                self.told.note(notify::Tell::Unregister, Instant::now());
            }
            Cmd::Tell(_, _) => {}
        }
    }

    fn disconnected(&mut self) {
        for (_, pending) in self.pending.drain() {
            if let Pending::Request(reply) = pending {
                let _ = reply.send(Err(CommandError::OutcomeUnknown));
            }
        }
        for sub in self.subs.values_mut() {
            sub.wire = None;
            sub.views.set_sync(SyncState::Stale);
        }
    }

    fn invalidate(&mut self) {
        self.told = notify::Told::default();
        for sub in self.subs.values() {
            sub.views.clear();
        }
    }

    fn guest(&self) -> bool {
        matches!(self.scope, Some((_, _, _, Role::Guest)))
    }

    fn prepare(&mut self, route: usize, hello: &ServerHello) {
        let scope = (route, hello.server.clone(), hello.log_id, hello.role);
        if self.scope.as_ref() != Some(&scope) || hello.role == Role::Unknown {
            self.invalidate();
        }
        self.scope = Some(scope);
        if self.guest() {
            for (_, sub) in self.subs.drain() {
                sub.views.fail("directory guests cannot subscribe".into());
            }
        }
        for sub in self.subs.values() {
            if sub.views.sequence() > hello.high_water {
                sub.views.clear();
            }
        }
    }

    async fn serve(
        &mut self,
        stream: Box<dyn Stream>,
        hello: &ServerHello,
        inbox: &mut mpsc::UnboundedReceiver<Cmd>,
    ) -> Ended {
        let heartbeat = heartbeat(hello);
        let silence = heartbeat * 3;
        let (mut reader, mut writer) = tokio::io::split(stream);
        let (frames_tx, mut frames) = mpsc::channel(64);
        let reading = tokio::spawn(async move {
            loop {
                let frame = timeout(silence, codec::read::<ServerFrame>(&mut reader)).await;
                let end = match frame {
                    Ok(Ok(Some(Decoded::Frame(frame)))) => Ok(frame),
                    Ok(Ok(Some(Decoded::Unknown(_) | Decoded::BadRequest { .. }))) => continue,
                    Ok(Ok(None)) => Err("the server closed the connection".to_owned()),
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(_) => Err("the server went silent".to_owned()),
                };
                let stop = end.is_err();
                if frames_tx.send(end).await.is_err() || stop {
                    return;
                }
            }
        });
        let mut out = Vec::new();
        self.subs.retain(|_, sub| !sub.views.is_closed());
        let keys: Vec<u64> = self.subs.keys().copied().collect();
        for key in keys {
            self.send_subscribe(key, &mut out);
        }
        for body in self.told.replay(Instant::now()) {
            self.say(body, &mut out);
        }
        let mut last_sent = Instant::now();
        let ended = loop {
            for frame in out.drain(..) {
                if let Err(e) = codec::write(&mut writer, &frame).await {
                    reading.abort();
                    return Ended::Dropped(e.to_string());
                }
                last_sent = Instant::now();
            }
            tokio::select! {
                frame = frames.recv() => match frame {
                    Some(Ok(frame)) => self.receive(frame, &mut out),
                    Some(Err(reason)) => break Ended::Dropped(reason),
                    None => break Ended::Dropped("the connection closed".to_owned()),
                },
                cmd = inbox.recv() => match cmd {
                    Some(cmd) => self.command(cmd, &mut out),
                    None => break Ended::ClientGone,
                },
                // Timed from the last frame sent, not from the last wake:
                // frames the server sends must not put the heartbeat off.
                () = tokio::time::sleep_until(last_sent + heartbeat) => {
                    out.push(ClientFrame::Heartbeat);
                }
            }
        };
        reading.abort();
        ended
    }

    fn command(&mut self, cmd: Cmd, out: &mut Vec<ClientFrame>) {
        match cmd {
            Cmd::Request {
                body,
                reply,
                connection,
            } => {
                if connection.has_changed().unwrap_or(true) {
                    let _ = reply.send(Err(CommandError::NotConnected));
                    return;
                }
                if self.guest()
                    && !matches!(
                        body,
                        RequestBody::ListContacts
                            | RequestBody::ResolveContact { .. }
                            | RequestBody::ProposeTask { .. }
                            | RequestBody::ReadProposalAnswer { .. }
                    )
                {
                    let _ = reply.send(Err(CommandError::Server {
                        code: ErrorCode::Forbidden,
                        message: "operation unavailable to directory guests".into(),
                    }));
                    return;
                }
                let id = self.call();
                self.pending.insert(id, Pending::Request(reply));
                out.push(ClientFrame::Request(RequestFrame { id, body }));
            }
            Cmd::Subscribe { key, kind, views } => {
                if views.is_closed() {
                    return;
                }
                if self.guest() {
                    views.fail("directory guests cannot subscribe".into());
                    return;
                }
                self.subs.insert(
                    key,
                    Sub {
                        kind,
                        views,
                        wire: None,
                        spent: 0,
                    },
                );
                self.send_subscribe(key, out);
            }
            Cmd::Unsubscribe(key) => {
                if let Some(Sub {
                    wire: Some(subscription),
                    ..
                }) = self.subs.remove(&key)
                {
                    let id = self.call();
                    self.pending.insert(id, Pending::Ignore);
                    out.push(ClientFrame::Request(RequestFrame {
                        id,
                        body: RequestBody::Unsubscribe { subscription },
                    }));
                }
            }
            Cmd::Tell(tell, connection) => {
                if self.guest() || connection.has_changed().unwrap_or(true) {
                    return;
                }
                if let Some(body) = self.told.note(tell, Instant::now()) {
                    self.say(body, out);
                }
            }
        }
    }

    /// Sends a request whose answer nobody waits for.
    fn say(&mut self, body: RequestBody, out: &mut Vec<ClientFrame>) {
        let id = self.call();
        self.pending.insert(id, Pending::Ignore);
        out.push(ClientFrame::Request(RequestFrame { id, body }));
    }

    /// Subscribes `key` under a new wire id, resuming a thread mirror from
    /// its cursor.
    fn send_subscribe(&mut self, key: u64, out: &mut Vec<ClientFrame>) {
        self.next_wire += 1;
        let wire = SubscriptionId(self.next_wire);
        let id = self.call();
        let Some(sub) = self.subs.get_mut(&key) else {
            return;
        };
        sub.wire = Some(wire);
        sub.spent = 0;
        sub.views.set_sync(SyncState::Syncing);
        let (target, after) = match sub.kind {
            Kind::Shell | Kind::Management => (Target::Shell, None),
            Kind::Thread(thread) => (
                Target::Thread { thread },
                sub.views
                    .has_mirror()
                    .then(|| sub.views.sequence())
                    .flatten(),
            ),
        };
        self.pending.insert(id, Pending::Subscribe(key, wire));
        out.push(ClientFrame::Request(RequestFrame {
            id,
            body: if sub.kind == Kind::Management {
                RequestBody::SubscribeManagement { subscription: wire }
            } else {
                RequestBody::Subscribe {
                    subscription: wire,
                    target,
                    after,
                }
            },
        }));
        if let Kind::Thread(_) = sub.kind {
            out.push(ClientFrame::Credit(Credit {
                subscription: wire,
                frames: CREDIT,
            }));
        }
    }

    /// Discards a subscription's mirror and takes it again from a snapshot.
    fn restart(&mut self, key: u64, out: &mut Vec<ClientFrame>) {
        let Some(sub) = self.subs.get(&key) else {
            return;
        };
        sub.views.clear();
        if let Some(subscription) = sub.wire {
            let id = self.call();
            self.pending.insert(id, Pending::Ignore);
            out.push(ClientFrame::Request(RequestFrame {
                id,
                body: RequestBody::Unsubscribe { subscription },
            }));
        }
        self.send_subscribe(key, out);
    }

    fn key_of(&self, wire: SubscriptionId) -> Option<u64> {
        self.subs
            .iter()
            .find(|(_, s)| s.wire == Some(wire))
            .map(|(k, _)| *k)
    }

    fn snapshot(&mut self, snapshot: &SnapshotFrame, out: &mut Vec<ClientFrame>) {
        let Some(key) = self.key_of(snapshot.subscription) else {
            return;
        };
        let sub = &self.subs[&key];
        let ok = match (&sub.views, &snapshot.body) {
            (Views::Shell(tx), SnapshotBody::Shell(shell)) => {
                tx.send_modify(|v| {
                    v.mirror = Some(ShellMirror {
                        sequence: snapshot.sequence,
                        shell: shell.clone(),
                    });
                    v.sync = SyncState::Live;
                });
                true
            }
            (Views::Thread(tx), SnapshotBody::Thread(thread)) => {
                let mirror = ThreadMirror::from_snapshot(snapshot.sequence, thread);
                tx.send_modify(|v| {
                    v.mirror = Some(mirror);
                    v.sync = SyncState::Live;
                });
                true
            }
            _ => false,
        };
        if !ok {
            self.restart(key, out);
        }
    }

    fn event(&mut self, event: &EventFrame, out: &mut Vec<ClientFrame>) {
        let Some(key) = self.key_of(event.subscription) else {
            return;
        };
        let sub = &self.subs[&key];
        let applied = sub.views.sequence() == event.previous
            && match (&sub.views, &event.body) {
                (Views::Shell(tx), EventBody::Shell(shell)) => {
                    let mut ok = false;
                    tx.send_modify(|v| {
                        if let Some(m) = v.mirror.as_mut() {
                            m.apply(event.sequence, shell);
                            ok = true;
                        }
                    });
                    ok
                }
                (Views::Thread(tx), EventBody::Thread(record)) => {
                    let mut ok = false;
                    tx.send_if_modified(|v| {
                        ok = v
                            .mirror
                            .as_mut()
                            .is_some_and(|m| m.apply(event.sequence, record).is_ok());
                        ok
                    });
                    ok
                }
                _ => false,
            };
        if !applied {
            self.restart(key, out);
        }
    }

    fn delta(&mut self, delta: &DeltaFrame, out: &mut Vec<ClientFrame>) {
        let Some(key) = self.key_of(delta.subscription) else {
            return;
        };
        let sub = self.subs.get_mut(&key).expect("found above");
        if let Views::Thread(tx) = &sub.views {
            tx.send_if_modified(|v| match v.mirror.as_mut() {
                Some(m) if m.thread() == delta.delta.thread => {
                    m.stream_delta(&delta.delta);
                    true
                }
                _ => false,
            });
        }
        sub.spent += 1;
        if sub.spent >= CREDIT / 2 {
            out.push(ClientFrame::Credit(Credit {
                subscription: delta.subscription,
                frames: sub.spent,
            }));
            sub.spent = 0;
        }
    }

    fn receive(&mut self, frame: ServerFrame, out: &mut Vec<ClientFrame>) {
        self.subs.retain(|_, s| !s.views.is_closed());
        match frame {
            ServerFrame::Hello(_) | ServerFrame::Heartbeat => {}
            ServerFrame::Response(response) => match self.pending.remove(&response.id) {
                Some(Pending::Request(reply)) => {
                    let _ = reply.send(Ok(response.body));
                }
                Some(Pending::Subscribe(key, wire)) => {
                    if let (Some(sub), ResponseBody::Subscribed { resumed: true }) = (
                        self.subs.get(&key).filter(|sub| sub.wire == Some(wire)),
                        &response.body,
                    ) {
                        sub.views.set_sync(SyncState::Live);
                    }
                }
                Some(Pending::Ignore) | None => {}
            },
            ServerFrame::Error(ErrorFrame { id, code, message }) => {
                match id.and_then(|id| self.pending.remove(&id)) {
                    Some(Pending::Request(reply)) => {
                        let _ = reply.send(Err(CommandError::Server { code, message }));
                    }
                    Some(Pending::Subscribe(key, wire)) => {
                        if let Some(sub) =
                            self.subs.get_mut(&key).filter(|sub| sub.wire == Some(wire))
                        {
                            sub.wire = None;
                            sub.views.fail(message);
                        }
                    }
                    Some(Pending::Ignore) | None => {}
                }
            }
            ServerFrame::Snapshot(snapshot) => self.snapshot(&snapshot, out),
            ServerFrame::Event(event) => self.event(&event, out),
            ServerFrame::Delta(delta) => self.delta(&delta, out),
            ServerFrame::Notification(frame) => {
                // Nobody listening is not an error.
                if !self.guest() {
                    let _ = self.notices.send(frame.notification);
                }
            }
            ServerFrame::Resync(resync) => {
                if let Some(key) = self.key_of(resync.subscription) {
                    // The server already ended it; subscribe afresh.
                    if let Some(sub) = self.subs.get_mut(&key) {
                        sub.wire = None;
                    }
                    if let Some(sub) = self.subs.get(&key) {
                        sub.views.clear();
                    }
                    self.send_subscribe(key, out);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use botd_domain::{EventFilter, NotifiedEvent};
    use botd_protocol::Presence;

    use super::*;

    #[test]
    fn backoff_is_capped_and_grows() {
        assert!(backoff(1) <= Duration::from_millis(200));
        assert!(backoff(20) <= MAX_BACKOFF);
        assert!(backoff(20) >= MAX_BACKOFF / 2);
    }

    #[test]
    fn a_notification_frame_reaches_the_receivers_and_a_report_goes_out() {
        let (notices, mut heard) = broadcast::channel(4);
        let mut conn = Conn {
            subs: HashMap::new(),
            pending: HashMap::new(),
            next_call: 0,
            next_wire: 0,
            scope: None,
            told: notify::Told::default(),
            notices,
        };
        let notification = Notification {
            event: NotifiedEvent::TaskFailed,
            at: botd_domain::Timestamp(1),
            title: "Failed".to_owned(),
            detail: None,
            bot: None,
            thread: None,
            task: None,
            ask: None,
        };
        let mut out = Vec::new();
        conn.receive(
            ServerFrame::Notification(botd_protocol::NotificationFrame {
                notification: notification.clone(),
            }),
            &mut out,
        );
        assert_eq!(heard.try_recv().unwrap(), notification);

        let (_tx, status) = watch::channel(Status::Connecting);
        conn.command(
            Cmd::Tell(
                notify::Tell::Presence {
                    presence: Presence::Focused,
                    viewing: None,
                },
                status.clone(),
            ),
            &mut out,
        );
        conn.command(
            Cmd::Tell(notify::Tell::Register(EventFilter::All), status),
            &mut out,
        );
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn command_ids_are_version_7() {
        assert_eq!(command_id().as_uuid().get_version_num(), 7);
    }
}
