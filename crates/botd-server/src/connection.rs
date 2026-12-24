//! One client connection: the hello exchange, the role table, requests,
//! and the writer that drains the connection's queue.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use botd_domain::{
    CommandId, EventFilter, ItemId, Origin, ProjectCommand, ProjectId, ProjectSelector, ThreadId,
};
use botd_engine::{Engine, EngineError, MemoryError, Outcome};
use botd_protocol::codec::{self, Decoded, FrameError};
use botd_protocol::pairing::Fingerprint;
use botd_protocol::{
    CallId, ClientFrame, ClientHello, CommandOutcome, DeviceRole, ErrorCode, ErrorFrame,
    PROTOCOL_VERSION, ProfileSessions, RequestBody, RequestFrame, ResponseBody, ResponseFrame,
    ResyncFrame, ResyncReason, Role, ServerFrame, ServerHello,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio::time::{Instant, timeout, timeout_at};

use crate::activity;
use crate::agent_command;
use crate::captures;
use crate::configure;
use crate::devices::{self, Devices, REFUSAL_DELAY};
use crate::hub::{self, Answer, ConnId, Inbox, Outbox};
use crate::tasks;

mod guest;

/// How long a quiet side waits before it sends a heartbeat, unless
/// [`Server::heartbeat`](crate::Server::heartbeat) sets another interval.
/// A side that hears nothing for three intervals closes the connection.
pub const HEARTBEAT: Duration = Duration::from_secs(10);

/// The largest hello a TCP peer may send before it authenticated: room for
/// a token or a proof, a client name and a device name.
const MAX_TCP_HELLO: u32 = 4 * 1024;

/// How many requests of one connection may be in flight. Past it the
/// server stops reading the connection until one is answered, so a client
/// that sends requests and reads nothing costs a bounded amount.
pub(crate) const MAX_IN_FLIGHT: usize = 64;

/// Who is on the other end, as the server decided from its process.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Caller {
    /// The user, or something the user runs.
    Operator,
    /// A paired reader, or an unidentified local peer refused at hello.
    Observer,
    Guest,
    /// A harness's process or one it started.
    Agent {
        /// The thread of the harness process the ledger names. It is the
        /// one thread the agent may read the activity of, and an entry that
        /// names none gives the agent none.
        thread: Option<ThreadId>,
    },
}

impl Caller {
    /// The role the hello tells the peer, and the role table goes by.
    pub(crate) const fn role(self) -> Role {
        match self {
            Self::Operator => Role::Operator,
            Self::Observer => Role::Observer,
            Self::Guest => Role::Guest,
            Self::Agent { .. } => Role::Agent,
        }
    }
}

/// What every connection shares.
pub(crate) struct Context {
    pub(crate) engine: Engine,
    pub(crate) proposals: Option<crate::proposals::Worker>,
    pub(crate) dispatcher: Option<crate::links::sender::dispatch::Dispatcher>,
    pub(crate) reviews: Option<crate::links::PeerReviews>,
    pub(crate) hub: mpsc::UnboundedSender<hub::Msg>,
    pub(crate) info: crate::info::Info,
    pub(crate) next: AtomicU64,
    pub(crate) heartbeat: Duration,
    /// Where the configuration is read from again for a project's defaults,
    /// and the flags that stay in force over it.
    pub(crate) paths: botd_config::XdgPaths,
    pub(crate) flags: Vec<String>,
    /// The devices paired over TCP.
    pub(crate) devices: Arc<Devices>,
}

/// Where a connection came from.
pub(crate) enum Peer {
    /// The local socket, or a bridge to it, whose peer the server read from
    /// its process.
    Local(Caller),
    /// A TLS connection, which authenticates in its hello.
    Tcp(Tcp),
}

/// A TCP connection that has not authenticated yet.
pub(crate) struct Tcp {
    /// The server's own certificate's, which a pairing proof covers.
    pub(crate) fingerprint: Fingerprint,
    pub(crate) from: IpAddr,
    /// When the hello must have arrived, counted from the accept.
    pub(crate) deadline: Instant,
    /// One of the server's places for connections that have not
    /// authenticated, given back once this one has.
    pub(crate) permit: OwnedSemaphorePermit,
}

impl Caller {
    /// The origin of what this connection changes. Only an operator may
    /// change anything, and an operator is the user, on the server's own
    /// socket, so the origin is the owner typing on the local device. It is
    /// made once, when the connection is accepted, from who the peer is
    /// and nothing a frame says.
    fn origin(self, identity: &botd_domain::Identity) -> Option<Origin> {
        matches!(self, Self::Operator).then(|| identity.local_origin())
    }
}

/// The error for a request the connection's role allowed through `allowed`
/// but that carries no origin: a state change on a connection that is no
/// operator's. `allowed` makes this unreachable; it answers instead of
/// panicking should the two drift.
fn no_origin(id: CallId) -> ServerFrame {
    error(
        id,
        ErrorCode::Forbidden,
        "this connection cannot change anything".to_owned(),
    )
}

/// Whether `role` may send `request`. Every request is listed, so a new
/// one is refused to everyone until someone decides who may send it.
///
/// An agent may describe the server and read the activity of its own
/// thread, which the request handler scopes to the thread the ledger names
/// for its process. It may also run a command of `botd` with `agent_command`,
/// which the engine checks against the access of its bot. It reads nothing
/// else, and changes nothing but that.
///
/// Only paired observers reach this table. They may read events but
/// never the activity log, which includes prompts and memory calls.
fn allowed(role: Role, request: &RequestBody) -> bool {
    if role == Role::Guest {
        return matches!(
            request,
            RequestBody::ListContacts
                | RequestBody::ResolveContact { .. }
                | RequestBody::ProposeTask { .. }
                | RequestBody::ReadProposalAnswer { .. }
        );
    }
    let reader = matches!(role, Role::Operator | Role::Observer);
    match request {
        RequestBody::DescribeServer { project: None } => true,
        RequestBody::DescribeServer { project: Some(_) } => matches!(role, Role::Operator),
        RequestBody::InspectTurn { .. }
        | RequestBody::ListContacts
        | RequestBody::ResolveContact { .. }
        | RequestBody::Subscribe { .. }
        | RequestBody::Unsubscribe { .. }
        | RequestBody::ItemOutput { .. }
        | RequestBody::ReadTask { .. }
        | RequestBody::ListDevices => reader,
        RequestBody::CurateMemory { call, .. } if call.reads_only() => reader,
        RequestBody::QueryActivity { .. } => matches!(role, Role::Operator | Role::Agent),
        RequestBody::AgentCommand { .. } => role == Role::Agent,
        RequestBody::ProposeTask { .. } | RequestBody::ReadProposalAnswer { .. } => false,
        RequestBody::RunProposal { .. }
        | RequestBody::ReleaseProposal { .. }
        | RequestBody::GrantProposal { .. }
        | RequestBody::ReadProposal { .. }
        | RequestBody::RevokeProposal { .. }
        | RequestBody::ReviewPeerWorker { .. }
        | RequestBody::ConfirmPeerWorker { .. }
        | RequestBody::ReviewPeerRestage { .. }
        | RequestBody::RestagePeerTask { .. }
        | RequestBody::ReviewPeerSend { .. }
        | RequestBody::SendPeerTask { .. }
        | RequestBody::RevokePeerLink { .. }
        | RequestBody::ReadPeerDecision { .. }
        | RequestBody::ReviewPeerTask { .. }
        | RequestBody::DecidePeerTask { .. }
        | RequestBody::SubscribeManagement { .. }
        | RequestBody::ThreadCommand { .. }
        | RequestBody::ProjectCommand { .. }
        | RequestBody::BotCommand { .. }
        | RequestBody::SubmitTask { .. }
        | RequestBody::Capture { .. }
        | RequestBody::CurateMemory { .. }
        | RequestBody::PreviewBotModel { .. }
        | RequestBody::ReadBotSettings { .. }
        | RequestBody::SaveBotSettings { .. }
        | RequestBody::Configure { .. }
        | RequestBody::ReportPresence { .. }
        | RequestBody::RegisterNotifier { .. }
        | RequestBody::UnregisterNotifier
        | RequestBody::PruneActivity { .. }
        | RequestBody::CreateGuestCode { .. }
        | RequestBody::CreatePairingCode { .. }
        | RequestBody::RevokeDevice { .. } => role == Role::Operator,
    }
}

/// Serves one connection until either side closes it, or until the device
/// it authenticated as is revoked.
pub(crate) async fn serve(
    context: Arc<Context>,
    reader: impl AsyncRead + Unpin,
    writer: impl AsyncWrite + Unpin + Send + 'static,
    peer: Peer,
) {
    let conn = context.next.fetch_add(1, Ordering::Relaxed);
    let (outbox, inbox) = Outbox::new(matches!(peer, Peer::Local(Caller::Operator)));
    let revoked = Arc::new(Notify::new());
    // One task, so aborting the connection stops both halves.
    // Requests end with the connection's task, as when the server stops.
    let mut requests = tokio::task::JoinSet::new();
    let reading = async {
        read(
            &context,
            conn,
            reader,
            &outbox,
            (peer, &revoked),
            &mut requests,
        )
        .await;
        // A client that closed its side still gets the answers in flight.
        while requests.join_next().await.is_some() {}
        let _ = context.hub.send(hub::Msg::Disconnect { conn });
        drop(outbox);
    };
    tokio::select! {
        _ = async { tokio::join!(reading, write(&context, conn, writer, inbox)) } => {}
        () = revoked.notified() => {
            let _ = context.hub.send(hub::Msg::Disconnect { conn });
        }
    }
    context.devices.detach(conn);
}

/// What a connection that cannot go on is told.
fn fail(code: ErrorCode, message: String) -> ServerFrame {
    ServerFrame::Error(ErrorFrame {
        id: None,
        code,
        message,
    })
}

/// The hello exchange. `None` when the connection ends here, after the
/// client was told why where it could be.
async fn greet(
    context: &Arc<Context>,
    conn: ConnId,
    reader: &mut (impl AsyncRead + Unpin),
    outbox: &Outbox,
    (peer, revoked): (Peer, &Arc<Notify>),
) -> Option<(Caller, Option<Origin>)> {
    let identity = context.engine.identity();
    let (caller, by, paired) = match peer {
        Peer::Local(caller) => {
            let silence = context.heartbeat * 3;
            let hello = match timeout(silence, codec::read::<ClientFrame>(reader)).await {
                Ok(Ok(Some(Decoded::Frame(ClientFrame::Hello(hello))))) => hello,
                Ok(Ok(None) | Err(_)) | Err(_) => return None,
                Ok(Ok(Some(_))) => {
                    let message = "the first frame must be a hello".to_owned();
                    outbox.send(fail(ErrorCode::HelloRequired, message)).await;
                    return None;
                }
            };
            if let Some((code, message)) = mismatch(&hello) {
                outbox.send(fail(code, message)).await;
                return None;
            }
            if caller == Caller::Observer {
                tracing::warn!(conn, "refused an unidentified local peer");
                let message = "cannot verify the local peer".to_owned();
                outbox.send(fail(ErrorCode::Forbidden, message)).await;
                return None;
            }
            (caller, caller.origin(identity), None)
        }
        Peer::Tcp(tcp) => {
            let device = authenticate(context, conn, reader, revoked, &tcp).await;
            drop(tcp.permit);
            let device = match device {
                Ok(device) => device,
                Err(refusal) => {
                    if let Some((code, message)) = refusal {
                        outbox.send(fail(code, message)).await;
                    }
                    return None;
                }
            };
            let (caller, by) = match device.role {
                DeviceRole::Operator => (
                    Caller::Operator,
                    Some(identity.device_origin(device.device.clone())),
                ),
                DeviceRole::Observer => (Caller::Observer, None),
                DeviceRole::Guest => (Caller::Guest, None),
            };
            (caller, by, device.paired)
        }
    };
    let (log_id, high_water) = if caller == Caller::Guest {
        (
            botd_domain::LogId::from_u128(uuid::Uuid::now_v7().as_u128()),
            None,
        )
    } else {
        #[expect(
            clippy::redundant_closure_for_method_calls,
            reason = "naming the reader's type would import the store, which the server may not"
        )]
        let Ok(high_water) = context.engine.read(|r| r.high_water()).await else {
            let message = "the server cannot read its log; retry shortly".to_owned();
            outbox.send(fail(ErrorCode::NotReady, message)).await;
            return None;
        };
        (context.engine.log_id(), high_water)
    };
    tracing::debug!(conn, role = ?caller.role(), "a client connected");
    outbox
        .send(ServerFrame::Hello(ServerHello {
            protocol: PROTOCOL_VERSION,
            server: context.info.get().name,
            log_id,
            high_water,
            role: caller.role(),
            heartbeat_ms: u64::try_from(context.heartbeat.as_millis()).unwrap_or(u64::MAX),
            paired,
        }))
        .await;
    Some((caller, by))
}

/// What ends a connection whose hello speaks another protocol.
fn mismatch(hello: &ClientHello) -> Option<devices::Refusal> {
    if hello.protocol == PROTOCOL_VERSION {
        return None;
    }
    let older = if hello.protocol < PROTOCOL_VERSION {
        "update the client"
    } else {
        "update the server"
    };
    let message = format!(
        "the client speaks protocol {} and the server {PROTOCOL_VERSION}: {older}",
        hello.protocol
    );
    Some((ErrorCode::VersionMismatch, message))
}

/// Reads a TCP peer's hello, small and before its deadline, and
/// authenticates it. Nothing is answered before it authenticated: a peer
/// that sends anything else, or a credential that fails, is refused after
/// [`REFUSAL_DELAY`], and a protocol mismatch is reported only to a hello
/// that would have authenticated. `Err(None)` closes with no answer.
async fn authenticate(
    context: &Arc<Context>,
    conn: ConnId,
    reader: &mut (impl AsyncRead + Unpin),
    revoked: &Arc<Notify>,
    tcp: &Tcp,
) -> Result<devices::Authenticated, Option<devices::Refusal>> {
    let read = timeout_at(
        tcp.deadline,
        codec::read_limited::<ClientFrame>(reader, MAX_TCP_HELLO),
    )
    .await;
    let hello = match read {
        Ok(Ok(Some(Decoded::Frame(ClientFrame::Hello(hello))))) => hello,
        Ok(Ok(None) | Err(_)) | Err(_) => return Err(None),
        Ok(Ok(Some(_))) => return Err(Some(refused(devices::unauthenticated()).await)),
    };
    if let Some(mismatch) = mismatch(&hello) {
        let recognized = context
            .devices
            .recognizes(&hello, &tcp.fingerprint, tcp.from);
        return Err(Some(match recognized {
            Ok(()) => mismatch,
            Err(refusal) => refused(refusal).await,
        }));
    }
    let caller = devices::Caller {
        from: tcp.from,
        conn,
        close: Arc::clone(revoked),
    };
    match context
        .devices
        .authenticate(&hello, &tcp.fingerprint, caller)
    {
        Ok(device) => {
            tracing::debug!(conn, client = %hello.client, device = %device.device, "a device authenticated");
            Ok(device)
        }
        Err(refusal) => Err(Some(refused(refusal).await)),
    }
}

/// A refusal, after the same wait for every one, so a guess learns nothing
/// from the time it took and costs a second.
async fn refused(refusal: devices::Refusal) -> devices::Refusal {
    tokio::time::sleep(REFUSAL_DELAY).await;
    refusal
}

#[derive(Default)]
struct ConnectionState {
    log_turn: tokio::sync::Mutex<()>,
    form: configure::FormSlot,
    dispatch: tokio::sync::Mutex<Option<crate::links::sender::dispatch::Challenge>>,
    review: tokio::sync::Mutex<Option<crate::links::Challenge>>,
}

fn paired_refusal(context: &Context, body: &RequestBody) -> Option<&'static str> {
    match body {
        RequestBody::RunProposal { .. }
        | RequestBody::ReleaseProposal { .. }
        | RequestBody::GrantProposal { .. }
        | RequestBody::ReadProposal { .. }
        | RequestBody::RevokeProposal { .. } => Some("proposal review requires a local operator"),
        RequestBody::CreateGuestCode { .. } => Some("guest invitations require a local operator"),
        RequestBody::CurateMemory { .. } if context.engine.scoped_memory() => {
            Some("memory access denied")
        }
        RequestBody::ReviewPeerWorker { .. }
        | RequestBody::ConfirmPeerWorker { .. }
        | RequestBody::ReviewPeerRestage { .. }
        | RequestBody::RestagePeerTask { .. }
        | RequestBody::ReviewPeerSend { .. }
        | RequestBody::SendPeerTask { .. }
        | RequestBody::RevokePeerLink { .. }
        | RequestBody::ReadPeerDecision { .. }
        | RequestBody::ReviewPeerTask { .. }
        | RequestBody::DecidePeerTask { .. } => Some("peer review requires a local operator"),
        RequestBody::QueryActivity { .. } | RequestBody::PruneActivity { .. } => {
            Some("activity administration requires a local connection")
        }
        _ => None,
    }
}

async fn read(
    context: &Arc<Context>,
    conn: ConnId,
    mut reader: impl AsyncRead + Unpin,
    outbox: &Outbox,
    peer: (Peer, &Arc<Notify>),
    requests: &mut tokio::task::JoinSet<()>,
) {
    let silence = context.heartbeat * 3;
    let paired = matches!(&peer.0, Peer::Tcp(_));
    let Some((caller, by)) = greet(context, conn, &mut reader, outbox, peer).await else {
        return;
    };
    let in_flight = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    let state = Arc::new(ConnectionState::default());
    loop {
        while requests.try_join_next().is_some() {}
        let frame = match timeout(silence, codec::read::<ClientFrame>(&mut reader)).await {
            Ok(Ok(Some(Decoded::Frame(frame)))) => frame,
            Ok(Ok(Some(Decoded::Unknown(kind)))) => {
                tracing::debug!(conn, kind, "skipped a frame of an unknown type");
                continue;
            }
            Ok(Ok(Some(Decoded::BadRequest { id, code, message }))) => {
                outbox.send(error(id, code, message)).await;
                continue;
            }
            Ok(Err(codec::FrameError::Malformed(e))) => {
                return outbox.send(fail(ErrorCode::Malformed, e)).await;
            }
            Ok(Ok(None) | Err(_)) | Err(_) => return,
        };
        match frame {
            ClientFrame::Hello(_) => {
                let message = "hello was already exchanged".to_owned();
                return outbox.send(fail(ErrorCode::Malformed, message)).await;
            }
            ClientFrame::Heartbeat => {}
            ClientFrame::Credit(credit) => {
                let _ = context.hub.send(hub::Msg::Credit {
                    conn,
                    subscription: credit.subscription,
                    frames: credit.frames,
                });
            }
            ClientFrame::Request(RequestFrame { id, body }) => {
                if paired
                    && caller != Caller::Guest
                    && let Some(reason) = paired_refusal(context, &body)
                {
                    tracing::warn!(conn, reason, "paired operation refused");
                    outbox
                        .send(error(id, ErrorCode::Forbidden, reason.into()))
                        .await;
                    continue;
                }
                if !allowed(caller.role(), &body) {
                    tracing::warn!(conn, role = ?caller.role(), "request refused by role");
                    let message = format!(
                        "a connection with the {:?} role cannot do this",
                        caller.role()
                    );
                    outbox
                        .send(error(id, ErrorCode::Forbidden, message.to_lowercase()))
                        .await;
                    continue;
                }
                let Ok(permit) = Arc::clone(&in_flight).acquire_owned().await else {
                    return;
                };
                let (context, outbox) = (Arc::clone(context), outbox.clone());
                let state = Arc::clone(&state);
                let by = by.clone();
                // Subscription changes and credit share the same per-connection
                // order. The client may grant credit in the very next frame,
                // before the subscribe reply. A spawned request could let
                // that credit reach the hub before its subscription exists.
                let ordered = matches!(
                    body,
                    RequestBody::Subscribe { .. }
                        | RequestBody::SubscribeManagement { .. }
                        | RequestBody::Unsubscribe { .. }
                );
                let handle = async move {
                    let frame = if local_thread(&context, caller, &body).await {
                        request(&context, conn, &outbox, (caller, by), &state, id, body).await
                    } else {
                        error(id, ErrorCode::Forbidden, "thread access denied".into())
                    };
                    outbox.send(frame).await;
                    drop(permit);
                };
                if ordered {
                    Box::pin(handle).await;
                } else {
                    requests.spawn(handle);
                }
            }
        }
    }
}

/// The server, with each profile's sessions as they stand now, and the defaults of `project` when the request names one.
async fn describe(
    context: &Context,
    project: Option<ProjectSelector>,
    management: bool,
) -> Result<ResponseBody, (ErrorCode, String)> {
    let mut info = context.info.get();
    if let Some(project) = project {
        let root = context
            .engine
            .project_root(&project)
            .await
            .map_err(|e| crate::tasks::failure(&e))?;
        let (paths, flags, profiles) = (
            context.paths.clone(),
            context.flags.clone(),
            info.profiles.clone(),
        );
        // A configuration that does not load now leaves the last valid one
        // in force, as for the rest of the server, so a bad edit never stops
        // a new thread from starting: it takes the global defaults.
        let loaded = tokio::task::spawn_blocking(move || {
            crate::info::project_defaults(&paths, &flags, &root, &profiles)
        })
        .await
        .map_err(|e| (ErrorCode::Internal, e.to_string()))?;
        match loaded {
            Ok(defaults) => info.defaults = defaults,
            Err(e) => tracing::warn!("project defaults: the configuration does not load: {e}"),
        }
    }
    for profile in &mut info.profiles {
        let count = context.engine.sessions(&profile.profile);
        profile.sessions = count.max.map(|max| ProfileSessions {
            running: u32::try_from(count.running).unwrap_or(u32::MAX),
            max: u32::try_from(max.get()).unwrap_or(u32::MAX),
        });
    }
    if !management
        && !context
            .engine
            .contact_bots(None)
            .iter()
            .any(|(_, n, _)| Some(n.as_str()) == info.default_bot.as_deref())
    {
        info.default_bot = None;
    }
    Ok(ResponseBody::Server(info))
}

async fn ask(
    context: &Context,
    id: CallId,
    msg: hub::Msg,
    rx: oneshot::Receiver<Answer>,
) -> ServerFrame {
    let _ = context.hub.send(msg);
    reply(
        id,
        rx.await.unwrap_or_else(|_| {
            Err((
                ErrorCode::Internal,
                "the server is shutting down".to_owned(),
            ))
        }),
    )
}

async fn subscribe(
    context: &Context,
    channel: (ConnId, Outbox, CallId),
    subscription: botd_protocol::SubscriptionId,
    target: botd_protocol::Target,
    after: Option<botd_domain::Sequence>,
) -> ServerFrame {
    let (conn, outbox, id) = channel;
    let (reply, rx) = oneshot::channel();
    let msg = hub::Msg::Subscribe {
        conn,
        outbox,
        subscription,
        target,
        after,
        reply,
    };
    ask(context, id, msg, rx).await
}

async fn inspect_turn(context: &Context, thread: ThreadId) -> ResponseBody {
    use botd_protocol::TurnInspection;
    let result = context
        .engine
        .inspect_turn(thread)
        .await
        .map_or(TurnInspection::Unavailable, |(turn, observation)| {
            TurnInspection::Observed { turn, observation }
        });
    ResponseBody::TurnObservation { thread, result }
}

/// A device request names its thread. An agent's thread comes only from
/// the process ledger. The hub owns the history used for this decision.
async fn local_thread(context: &Context, caller: Caller, body: &RequestBody) -> bool {
    let thread = match body {
        RequestBody::InspectTurn { thread }
        | RequestBody::ThreadCommand { thread, .. }
        | RequestBody::ItemOutput { thread, .. } => *thread,
        RequestBody::QueryActivity { .. } | RequestBody::AgentCommand { .. } => {
            let Caller::Agent {
                thread: Some(thread),
            } = caller
            else {
                return true;
            };
            thread
        }
        _ => return true,
    };
    let (reply, answer) = oneshot::channel();
    context
        .hub
        .send(hub::Msg::LocalThread { thread, reply })
        .is_ok()
        && answer.await.unwrap_or(false)
}

async fn contacts(
    context: &Context,
    id: CallId,
    address: Option<botd_domain::Address>,
) -> ServerFrame {
    let (reply, rx) = oneshot::channel();
    ask(context, id, hub::Msg::Contacts { address, reply }, rx).await
}

async fn dispatch(
    context: &Context,
    state: &ConnectionState,
    id: CallId,
    by: Option<Origin>,
    body: RequestBody,
) -> ServerFrame {
    let refused = || error(id, ErrorCode::Forbidden, "peer dispatch unavailable".into());
    let (Some(sender), Some(by)) = (&context.dispatcher, by) else {
        return refused();
    };
    let mut slot = state.dispatch.lock().await;
    match sender
        .answer(&context.engine, &context.paths, &by, body, &mut slot)
        .await
    {
        Some(Ok(body)) => ServerFrame::Response(ResponseFrame { id, body }),
        Some(Err(())) => {
            tracing::warn!("peer dispatch outcome unknown");
            error(
                id,
                ErrorCode::Internal,
                "peer dispatch outcome unknown".into(),
            )
        }
        None => {
            tracing::warn!("peer dispatch refused");
            refused()
        }
    }
}

async fn peer_review(
    context: &Context,
    state: &ConnectionState,
    id: CallId,
    by: Option<Origin>,
    body: RequestBody,
) -> ServerFrame {
    let refused = || error(id, ErrorCode::Forbidden, "peer review unavailable".into());
    let (Some(desk), Some(by)) = (&context.reviews, by) else {
        return refused();
    };
    let mut challenge = state.review.lock().await;
    match desk.answer(&by, body, &mut challenge).await {
        Some(Ok(body)) => ServerFrame::Response(ResponseFrame { id, body }),
        Some(Err(())) => error(
            id,
            ErrorCode::Internal,
            "peer operation outcome unknown".into(),
        ),
        None => refused(),
    }
}

async fn unsubscribe(
    context: &Context,
    conn: ConnId,
    id: CallId,
    subscription: botd_protocol::SubscriptionId,
) -> ServerFrame {
    let (reply, rx) = oneshot::channel();
    let msg = hub::Msg::Unsubscribe {
        conn,
        subscription,
        reply,
    };
    ask(context, id, msg, rx).await
}

/// Answers one request. Each runs on its own, so a slow one does not hold
/// up the next.
async fn request(
    context: &Context,
    conn: ConnId,
    outbox: &Outbox,
    (caller, by): (Caller, Option<Origin>),
    state: &ConnectionState,
    id: CallId,
    body: RequestBody,
) -> ServerFrame {
    if caller == Caller::Guest {
        return guest::answer(context, conn, id, body);
    }
    let respond = |body| ServerFrame::Response(ResponseFrame { id, body });
    match body {
        body @ (RequestBody::ReviewPeerWorker { .. }
        | RequestBody::ConfirmPeerWorker { .. }
        | RequestBody::ReviewPeerRestage { .. }
        | RequestBody::RestagePeerTask { .. }
        | RequestBody::ReviewPeerSend { .. }
        | RequestBody::SendPeerTask { .. }) => dispatch(context, state, id, by, body).await,
        body @ (RequestBody::RevokePeerLink { .. }
        | RequestBody::ReadPeerDecision { .. }
        | RequestBody::ReviewPeerTask { .. }
        | RequestBody::DecidePeerTask { .. }) => peer_review(context, state, id, by, body).await,
        RequestBody::ListContacts => contacts(context, id, None).await,
        RequestBody::ResolveContact { address } => contacts(context, id, Some(address)).await,
        RequestBody::SubscribeManagement { subscription } => {
            let mut admin = outbox.clone();
            admin.management = true;
            subscribe(
                context,
                (conn, admin, id),
                subscription,
                botd_protocol::Target::Shell,
                None,
            )
            .await
        }
        RequestBody::Subscribe {
            subscription,
            target,
            after,
        } => {
            subscribe(
                context,
                (conn, outbox.clone(), id),
                subscription,
                target,
                after,
            )
            .await
        }
        RequestBody::Unsubscribe { subscription } => {
            unsubscribe(context, conn, id, subscription).await
        }
        RequestBody::InspectTurn { thread } => respond(inspect_turn(context, thread).await),
        RequestBody::DescribeServer { project } => {
            reply(id, describe(context, project, outbox.management).await)
        }
        RequestBody::ItemOutput { thread, item } => item_output(context, id, thread, item).await,
        RequestBody::CurateMemory { bot, mind, call } => {
            curate(context, id, by, bot, mind, call).await
        }
        RequestBody::Configure { .. }
        | RequestBody::PreviewBotModel { .. }
        | RequestBody::ReadBotSettings { .. }
        | RequestBody::SaveBotSettings { .. } => reply(
            id,
            configure::dispatch(context, caller, by, &state.form, body).await,
        ),
        RequestBody::AgentCommand { tool, arguments } => reply(
            id,
            agent_command::answer(&context.engine, caller, &tool, arguments).await,
        ),
        RequestBody::QueryActivity { query } => reply(
            id,
            activity::query(&context.engine, caller, &state.log_turn, query).await,
        ),
        body @ (RequestBody::PruneActivity { .. }
        | RequestBody::ThreadCommand { .. }
        | RequestBody::SubmitTask { .. }
        | RequestBody::Capture { .. }
        | RequestBody::BotCommand { .. }
        | RequestBody::ProjectCommand { .. }) => match by {
            Some(by) => redact(change(context, id, by, body).await, id, outbox.management),
            None => no_origin(id),
        },
        RequestBody::ReadTask { task } => tasks::read(context, id, task).await,
        body @ (RequestBody::ReportPresence { .. }
        | RequestBody::RegisterNotifier { .. }
        | RequestBody::UnregisterNotifier) => respond(notify(context, conn, outbox, body)),
        body @ (RequestBody::RunProposal { .. }
        | RequestBody::ReleaseProposal { .. }
        | RequestBody::ReadProposalAnswer { .. }
        | RequestBody::GrantProposal { .. }
        | RequestBody::ReadProposal { .. }
        | RequestBody::RevokeProposal { .. }
        | RequestBody::ProposeTask { .. }
        | RequestBody::CreateGuestCode { .. }
        | RequestBody::CreatePairingCode { .. }
        | RequestBody::ListDevices
        | RequestBody::RevokeDevice { .. }) => device_request(context, id, by.as_ref(), body).await,
    }
}

async fn device_request(
    context: &Context,
    id: CallId,
    by: Option<&Origin>,
    body: RequestBody,
) -> ServerFrame {
    let respond = |body| ServerFrame::Response(ResponseFrame { id, body });
    match body {
        body @ (RequestBody::RunProposal { .. } | RequestBody::ReleaseProposal { .. })
            if by == Some(&context.engine.identity().local_origin()) =>
        {
            crate::proposals::review(context, id, body).await
        }
        body @ (RequestBody::GrantProposal { .. }
        | RequestBody::ReadProposal { .. }
        | RequestBody::RevokeProposal { .. })
            if by == Some(&context.engine.identity().local_origin()) =>
        {
            guest::review(context, id, body)
        }
        RequestBody::CreateGuestCode {
            person,
            bots,
            expires_at,
            label,
        } => {
            if by != Some(&context.engine.identity().local_origin())
                || !context.engine.guest_scope(&bots)
            {
                return error(
                    id,
                    ErrorCode::Forbidden,
                    "guest invitation unavailable".into(),
                );
            }
            match context
                .devices
                .create_guest_code(person, bots, expires_at, label)
            {
                Ok(code) => respond(ResponseBody::PairingCode(code)),
                Err((code, message)) => error(id, code, message),
            }
        }
        RequestBody::CreatePairingCode { role, label } => {
            match context.devices.create_code(role, label) {
                Ok(code) => respond(ResponseBody::PairingCode(code)),
                Err((code, message)) => error(id, code, message),
            }
        }
        RequestBody::ListDevices => match context.devices.try_list() {
            Ok(devices) => respond(ResponseBody::Devices { devices }),
            Err((code, message)) => error(id, code, message),
        },
        RequestBody::RevokeDevice { device } => match context.devices.revoke(&device) {
            Ok(closed) => respond(ResponseBody::DeviceRevoked { device, closed }),
            Err((code, message)) => error(id, code, message),
        },
        _ => error(
            id,
            ErrorCode::Forbidden,
            "device request unavailable".into(),
        ),
    }
}

/// Keep the engine's administrative name suggestions out of paired refusals.
fn redact(frame: ServerFrame, id: CallId, management: bool) -> ServerFrame {
    if !management && matches!(&frame, ServerFrame::Error(e) if e.code == ErrorCode::NoSuchBot) {
        error(id, ErrorCode::NoSuchBot, "bot unavailable".to_owned())
    } else {
        frame
    }
}

/// A front end's presence report or notifier registration, handed to the
/// hub's router. The router answers nothing, so the reply is immediate.
fn notify(context: &Context, conn: ConnId, outbox: &Outbox, body: RequestBody) -> ResponseBody {
    let outbox = outbox.clone();
    let (msg, answer) = match body {
        RequestBody::ReportPresence { presence, viewing } => (
            hub::Msg::Presence {
                conn,
                outbox,
                presence,
                viewing,
            },
            ResponseBody::PresenceReported,
        ),
        RequestBody::RegisterNotifier { events } => (
            hub::Msg::Notifier {
                conn,
                outbox,
                events: Some(EventFilter::from(events)),
            },
            ResponseBody::NotifierRegistered,
        ),
        _ => (
            hub::Msg::Notifier {
                conn,
                outbox,
                events: None,
            },
            ResponseBody::NotifierUnregistered,
        ),
    };
    let _ = context.hub.send(msg);
    answer
}

/// What a request that changes something does, for `by`, the origin the
/// connection was accepted with.
async fn change(context: &Context, id: CallId, by: Origin, body: RequestBody) -> ServerFrame {
    match body {
        RequestBody::PruneActivity { before } => {
            reply(id, activity::prune(&context.engine, by, before).await)
        }
        RequestBody::ThreadCommand {
            thread,
            command_id,
            command,
        } => answer(
            id,
            context
                .engine
                .dispatch(thread, command_id, by, command)
                .await,
        ),
        RequestBody::SubmitTask {
            command_id,
            prompt,
            bot,
            project,
            title,
            after,
        } => {
            let draft = tasks::Draft {
                prompt,
                bot,
                project,
                title,
                after,
            };
            tasks::submit(context, id, by, command_id, draft).await
        }
        RequestBody::Capture {
            command_id,
            text,
            bot,
            project,
        } => captures::capture(context, id, by, command_id, text, bot, project).await,
        RequestBody::BotCommand {
            bot,
            command_id,
            command,
        } => tasks::command(context, id, by, bot, command_id, command).await,
        RequestBody::ProjectCommand {
            project,
            command_id,
            command,
        } => project_command(context, id, by, project, command_id, command).await,
        _ => no_origin(id),
    }
}

/// Reads or changes a bot's memory. Reading is open to a reader, who has no
/// origin of its own, so what it does is the daemon's.
async fn curate(
    context: &Context,
    id: CallId,
    by: Option<Origin>,
    bot: botd_domain::BotName,
    mind: botd_domain::Mind,
    call: botd_domain::MemoryCall,
) -> ServerFrame {
    let acting = by.unwrap_or_else(|| context.engine.identity().daemon_origin(&[]));
    match context.engine.curate_memory(acting, &bot, mind, call).await {
        Ok(answer) => ServerFrame::Response(ResponseFrame {
            id,
            body: ResponseBody::Memory { answer },
        }),
        Err(e) => error(id, memory_code(&e), e.to_string()),
    }
}

/// One item's output, if it fits in a frame.
async fn item_output(context: &Context, id: CallId, thread: ThreadId, item: ItemId) -> ServerFrame {
    let (reply, rx) = oneshot::channel();
    let _ = context.hub.send(hub::Msg::ItemOutput {
        thread,
        item,
        reply,
    });
    let result = rx.await.ok().flatten();
    let body = ResponseBody::ItemOutput { result };
    if serde_json::to_vec(&body).map_or(usize::MAX, |b| b.len()) > hub::ROOM {
        let message = "the item's output does not fit in one frame".to_owned();
        return error(id, ErrorCode::TooLarge, message);
    }
    ServerFrame::Response(ResponseFrame { id, body })
}

/// A command for a project. A new project's root must be an absolute path.
async fn project_command(
    context: &Context,
    id: CallId,
    by: Origin,
    project: ProjectId,
    command_id: CommandId,
    command: ProjectCommand,
) -> ServerFrame {
    if let ProjectCommand::Create { root, .. } = &command
        && !std::path::Path::new(root).is_absolute()
    {
        return error(
            id,
            ErrorCode::Malformed,
            format!("a project root must be an absolute path, not `{root}`"),
        );
    }
    answer(
        id,
        context
            .engine
            .dispatch_project(project, command_id, by, command)
            .await,
    )
}

/// The frame for an answer or the error that took its place.
fn reply(id: CallId, answered: Result<ResponseBody, (ErrorCode, String)>) -> ServerFrame {
    match answered {
        Ok(body) => ServerFrame::Response(ResponseFrame { id, body }),
        Err((code, message)) => error(id, code, message),
    }
}

fn memory_code(error: &MemoryError) -> ErrorCode {
    match error {
        MemoryError::Unsupported(_) => ErrorCode::Unsupported,
        MemoryError::MemoryUnavailable(_) => ErrorCode::MemoryUnavailable,
    }
}

pub(crate) fn answer(id: CallId, outcome: Result<Outcome, EngineError>) -> ServerFrame {
    let body = match outcome {
        Ok(Outcome::Accepted { events }) => CommandOutcome::Accepted {
            events: events.end.0 - events.start.0,
            through: events
                .end
                .0
                .checked_sub(1)
                .filter(|s| *s > 0)
                .map(botd_domain::Sequence),
        },
        Ok(Outcome::Rejected(rejection)) => CommandOutcome::Rejected { rejection },
        Err(e) => return error(id, engine_code(&e), e.to_string()),
    };
    ServerFrame::Response(ResponseFrame {
        id,
        body: ResponseBody::Outcome(body),
    })
}

/// The wire's code for an engine error.
pub(crate) fn engine_code(error: &EngineError) -> ErrorCode {
    match error {
        EngineError::Unavailable => ErrorCode::Unavailable,
        EngineError::CommandIdTaken { .. } => ErrorCode::CommandIdTaken,
        EngineError::ReservedCommandId(_) => ErrorCode::ReservedCommandId,
        EngineError::ThreadStopped(_) => ErrorCode::ThreadStopped,
        EngineError::Open(_)
        | EngineError::Store(_)
        | EngineError::Ledger(_)
        | EngineError::Refused(_) => ErrorCode::Internal,
    }
}

pub(crate) fn error(id: CallId, code: ErrorCode, message: String) -> ServerFrame {
    ServerFrame::Error(ErrorFrame {
        id: Some(id),
        code,
        message,
    })
}

/// Drains the connection's queue onto the stream, tells it which
/// subscriptions to take again, and sends heartbeats while it is quiet.
///
/// A frame too large to write costs only its own subscription or request:
/// the subscription is told to start again and the request gets an error.
async fn write(
    context: &Context,
    conn: ConnId,
    mut writer: impl AsyncWrite + Unpin,
    mut inbox: Inbox,
) {
    let mut greeted = false;
    loop {
        // Queued frames first: a subscription is told to resync only after
        // every frame queued for it was written, so none follows the resync.
        let frames: Vec<ServerFrame> = tokio::select! {
            biased;
            frame = inbox.frames.recv() => match frame {
                Some(frame) => vec![frame],
                None => return,
            },
            lost = inbox.lost.take() => lost
                .into_iter()
                .map(|(subscription, reason)| ServerFrame::Resync(ResyncFrame {
                    subscription,
                    reason,
                }))
                .collect(),
            () = tokio::time::sleep(context.heartbeat), if greeted => vec![ServerFrame::Heartbeat],
        };
        for mut frame in frames {
            guest::recheck(&mut frame, &context.devices, conn, |bot| {
                context.engine.guest_scope(&[bot])
            });
            let instead = match codec::write(&mut writer, &frame).await {
                Ok(()) => {
                    greeted |= matches!(frame, ServerFrame::Hello(_));
                    continue;
                }
                Err(FrameError::TooLarge(_)) => too_large(context, conn, &frame),
                Err(_) => return,
            };
            tracing::warn!(conn, "a frame was too large to send");
            if let Some(instead) = instead
                && codec::write(&mut writer, &instead).await.is_err()
            {
                return;
            }
        }
    }
}

/// What to send in place of a frame too large to write.
fn too_large(context: &Context, conn: ConnId, frame: &ServerFrame) -> Option<ServerFrame> {
    match frame {
        ServerFrame::Response(ResponseFrame { id, .. }) => Some(error(
            *id,
            ErrorCode::TooLarge,
            "the answer does not fit in one frame".to_owned(),
        )),
        ServerFrame::Snapshot(botd_protocol::SnapshotFrame { subscription, .. })
        | ServerFrame::Event(botd_protocol::EventFrame { subscription, .. }) => {
            let _ = context.hub.send(hub::Msg::Drop {
                conn,
                subscription: *subscription,
            });
            Some(ServerFrame::Resync(ResyncFrame {
                subscription: *subscription,
                reason: ResyncReason::TooLarge,
            }))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use botd_domain::{ItemId, ThreadId};
    use botd_protocol::{SubscriptionId, Target};

    use super::*;

    #[test]
    fn turn_inspection_is_only_for_shell_readers() {
        let read = RequestBody::InspectTurn {
            thread: ThreadId::from_u128(7),
        };
        assert!(allowed(Role::Operator, &read));
        assert!(allowed(Role::Observer, &read));
        assert!(!allowed(Role::Agent, &read));
        assert!(!allowed(Role::Unknown, &read));
    }

    #[test]
    fn an_agent_may_describe_the_server_and_read_the_activity_but_not_the_events() {
        let thread = ThreadId::from_u128(1);
        let reads = [
            RequestBody::Subscribe {
                subscription: SubscriptionId(1),
                target: Target::Shell,
                after: None,
            },
            RequestBody::Subscribe {
                subscription: SubscriptionId(1),
                target: Target::Thread { thread },
                after: None,
            },
            RequestBody::ItemOutput {
                thread,
                item: ItemId::from_u128(2),
            },
        ];
        for read in &reads {
            assert!(!allowed(Role::Agent, read), "{read:?}");
            assert!(allowed(Role::Observer, read), "{read:?}");
        }
        assert!(allowed(
            Role::Agent,
            &RequestBody::DescribeServer { project: None }
        ));
        assert!(!allowed(Role::Unknown, &reads[0]));
    }

    /// The operator asks and prunes, an agent only asks, and the rest do
    /// neither.
    #[test]
    fn the_activity_log_is_read_by_operators_and_agents_and_pruned_by_operators() {
        let query = RequestBody::QueryActivity {
            query: botd_protocol::ActivityQuery::Show {
                id: "00000000".to_owned(),
            },
        };
        let prune = RequestBody::PruneActivity {
            before: "30d".parse().unwrap(),
        };
        for (role, asks, prunes) in [
            (Role::Operator, true, true),
            (Role::Agent, true, false),
            (Role::Observer, false, false),
            (Role::Unknown, false, false),
        ] {
            assert_eq!(allowed(role, &query), asks, "{role:?} asking");
            assert_eq!(allowed(role, &prune), prunes, "{role:?} pruning");
        }
    }

    /// Tasks are read by whoever may read the log, and filed and cancelled
    /// by the operator alone: an agent hands work to its own bot through its
    /// tools, never over the wire.
    #[test]
    fn tasks_are_read_by_readers_and_filed_and_cancelled_by_operators() {
        use botd_domain::{BotCommand, BotId, CommandId, TaskId};
        let task = TaskId::from_u128(1);
        let read = RequestBody::ReadTask { task };
        let submit = RequestBody::SubmitTask {
            after: Vec::new(),
            command_id: CommandId::from_u128(2),
            prompt: "x".to_owned(),
            bot: None,
            project: None,
            title: None,
        };
        let cancel = RequestBody::BotCommand {
            bot: BotId::from_u128(3),
            command_id: CommandId::from_u128(4),
            command: BotCommand::CancelTask { task },
        };
        for (role, reads, changes) in [
            (Role::Operator, true, true),
            (Role::Observer, true, false),
            (Role::Agent, false, false),
            (Role::Unknown, false, false),
        ] {
            assert_eq!(allowed(role, &read), reads, "{role:?} reading");
            assert_eq!(allowed(role, &submit), changes, "{role:?} submitting");
            assert_eq!(allowed(role, &cancel), changes, "{role:?} cancelling");
        }
    }

    /// A change of settings is made by a person, or by an agent held to its
    /// bot's access; an observer only reads, and a stranger does nothing.
    #[test]
    fn a_configure_request_is_for_operators_alone_and_an_agent_uses_the_command() {
        use botd_domain::{ConfigChange, ConfigFile};
        let change = RequestBody::Configure {
            change: ConfigChange::Unset {
                file: ConfigFile::Settings,
                key: "schedule.missed".to_owned(),
            },
        };
        for (role, may) in [
            (Role::Operator, true),
            (Role::Agent, false),
            (Role::Observer, false),
            (Role::Unknown, false),
        ] {
            assert_eq!(allowed(role, &change), may, "{role:?}");
        }
        let command = RequestBody::AgentCommand {
            tool: "configure".to_owned(),
            arguments: serde_json::json!({}),
        };
        for (role, may) in [
            (Role::Operator, false),
            (Role::Agent, true),
            (Role::Observer, false),
            (Role::Unknown, false),
        ] {
            assert_eq!(allowed(role, &command), may, "{role:?}");
        }
    }

    /// A thought is the operator's alone, as a task is: an agent files a
    /// thought through its tools. An answer to a decision is a command of the
    /// thread that raised it, so it is the operator's alone too.
    #[test]
    fn thoughts_and_answers_are_sent_by_operators_alone() {
        use botd_domain::{CommandId, DecisionAnswer, DecisionId, ThreadCommand, ThreadId};
        let capture = RequestBody::Capture {
            command_id: CommandId::from_u128(1),
            text: "x".to_owned(),
            bot: None,
            project: None,
        };
        let answer = RequestBody::ThreadCommand {
            thread: ThreadId::from_u128(2),
            command_id: CommandId::from_u128(4),
            command: ThreadCommand::AnswerDecision {
                decision: DecisionId::from_u128(3),
                answer: DecisionAnswer::Text {
                    text: "x".to_owned(),
                },
            },
        };
        for (role, sends) in [
            (Role::Operator, true),
            (Role::Observer, false),
            (Role::Agent, false),
            (Role::Unknown, false),
        ] {
            assert_eq!(allowed(role, &capture), sends, "{role:?} capturing");
            assert_eq!(allowed(role, &answer), sends, "{role:?} answering");
        }
    }

    #[test]
    fn memory_is_read_by_observers_and_changed_only_by_operators() {
        use botd_domain::{BotName, MemoryCall, MemoryId, MemoryQuery, Mind};
        let curate = |call| RequestBody::CurateMemory {
            bot: BotName::new("scout").unwrap(),
            mind: Mind::Bot,
            call,
        };
        let id = MemoryId::from_u128(1);
        let reads = [
            MemoryCall::Capabilities,
            MemoryCall::List(MemoryQuery::default()),
            MemoryCall::Read { id },
            MemoryCall::Export,
        ];
        let changes = [
            MemoryCall::Edit {
                id,
                change: botd_domain::MemoryChange::default(),
            },
            MemoryCall::Pin { id },
            MemoryCall::Unpin { id },
            MemoryCall::Forget { id },
            MemoryCall::Import { files: Vec::new() },
        ];
        for read in reads.map(curate) {
            assert!(allowed(Role::Operator, &read), "{read:?}");
            assert!(allowed(Role::Observer, &read), "{read:?}");
            assert!(!allowed(Role::Agent, &read), "{read:?}");
        }
        for change in changes.map(curate) {
            assert!(allowed(Role::Operator, &change), "{change:?}");
            assert!(!allowed(Role::Observer, &change), "{change:?}");
            assert!(!allowed(Role::Agent, &change), "{change:?}");
            assert!(!allowed(Role::Unknown, &change), "{change:?}");
        }
    }
}

#[cfg(test)]
mod form_roles {
    use super::*;
    #[test]
    fn only_operators_may_read_or_save_forms() {
        let bot = botd_domain::BotId::from_u128(7);
        for request in [
            RequestBody::ReadBotSettings { bot },
            RequestBody::PreviewBotModel {
                bot,
                expected_revision: "example".into(),
                choice: botd_protocol::ModelPreviewChoice::Inherit,
            },
            RequestBody::SaveBotSettings {
                bot,
                expected_revision: "example".into(),
                edits: vec![],
            },
        ] {
            assert!(allowed(Role::Operator, &request));
            for role in [Role::Agent, Role::Observer, Role::Unknown] {
                assert!(!allowed(role, &request));
            }
        }
    }
}
