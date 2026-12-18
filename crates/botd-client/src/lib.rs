//! The client runtime: connects to a botd server, keeps a mirror of each
//! subscription in step with it, and sends commands. It has no user
//! interface, so every front end can build on it.
//!
//! [`Client::connect`] opens the local socket, starting a server first when
//! none answers and [`ConnectOptions::autostart`] says how. The connection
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
//! retried with the same command id.

mod autostart;
mod mirror;

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use botd_domain::{
    BotCommand, BotId, BotName, CommandId, ItemId, ItemResult, LogId, MemoryAnswer, MemoryCall,
    Mind, ProjectCommand, ProjectId, Sequence, TaskId, ThreadCommand, ThreadId,
};
use botd_protocol::codec::{self, Decoded};
use botd_protocol::{
    ActivityAnswer, ActivityBound, ActivityQuery, CallId, ClientFrame, ClientHello, CommandOutcome,
    Credit, DeltaFrame, ErrorCode, ErrorFrame, EventBody, EventFrame, PROTOCOL_VERSION,
    ProjectSelector, RequestBody, RequestFrame, ResponseBody, Role, ServerFrame, ServerHello,
    ServerInfo, SnapshotBody, SnapshotFrame, SubscriptionId, Target, TaskDetail,
};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, timeout};

pub use autostart::AutoStart;
pub use mirror::{Mirror, ShellMirror, Streaming, SyncState, ThreadMirror, View};
/// The domain and protocol types this crate's API takes and returns.
pub use {botd_domain as domain, botd_protocol as protocol};

/// How long the client waits for the server's hello.
const HELLO: Duration = Duration::from_secs(30);
/// How long an auto-started server has to open its socket.
const STARTUP: Duration = Duration::from_secs(15);
/// The longest pause between reconnect attempts.
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Delta credit granted per thread subscription, topped up at half.
const CREDIT: u32 = 256;

/// Where and how to connect.
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    /// The server's local socket.
    pub socket: PathBuf,
    /// How to start a server when none answers. `None` turns auto-start off.
    pub autostart: Option<AutoStart>,
    /// The client's name and version, for the server's log.
    pub name: String,
}

/// Why a connection could not be made.
#[derive(Debug)]
pub enum ConnectError {
    /// Nothing answered on the socket, and no server could be started.
    Unreachable { socket: PathBuf, reason: String },
    /// The server refused the connection.
    Refused { code: ErrorCode, message: String },
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable { socket, reason } => {
                write!(f, "no botd server at {}: {reason}", socket.display())
            }
            Self::Refused { message, .. } => {
                write!(f, "the server refused the connection: {message}")
            }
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
    commands: mpsc::UnboundedSender<Cmd>,
    status: watch::Receiver<Status>,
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

/// The work a client hands a bot with [`Client::submit_task`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NewTask {
    /// The work, in the person's words.
    pub prompt: String,
    /// The bot's name. `None` is the server's default bot.
    pub bot: Option<BotName>,
    /// Where the work happens. `None` is the bot's home.
    pub project: Option<ProjectSelector>,
    /// A line to show for the task. `None` is the prompt's first line.
    pub title: Option<String>,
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
        let (stream, hello) = open(&options, true).await?;
        let (status_tx, status) = watch::channel(Status::Connecting);
        let (commands, inbox) = mpsc::unbounded_channel();
        tokio::spawn(run(options, stream, hello, status_tx, inbox));
        Ok(Self { commands, status })
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    /// Follows the shell: projects, thread summaries and the decision queue.
    pub fn subscribe_shell(&self) -> Subscription<ShellMirror> {
        self.subscribe(Kind::Shell, Views::Shell)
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

    pub async fn describe_server(&self) -> Result<ServerInfo, CommandError> {
        match self.request(RequestBody::DescribeServer).await? {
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

    /// Sends a command to a bot, with the same retry rule.
    pub async fn bot_command(
        &self,
        bot: BotId,
        id: CommandId,
        command: BotCommand,
    ) -> Result<CommandOutcome, CommandError> {
        let body = RequestBody::BotCommand {
            bot,
            command_id: id,
            command,
        };
        outcome(self.request(body).await?)
    }

    /// Hands a bot work, which it files as a task, and returns the task and
    /// the bot that took it. The task's id comes from `id`, so a retry under
    /// the same one files no second. With no `bot`, the server's default bot
    /// takes it.
    pub async fn submit_task(
        &self,
        id: CommandId,
        task: NewTask,
    ) -> Result<(TaskId, BotId), CommandError> {
        let body = RequestBody::SubmitTask {
            command_id: id,
            prompt: task.prompt,
            bot: task.bot,
            project: task.project,
            title: task.title,
        };
        match self.request(body).await? {
            ResponseBody::TaskSubmitted { task, bot } => Ok((task, bot)),
            other => Err(unexpected(&other)),
        }
    }

    /// Reads one task in full.
    pub async fn read_task(&self, task: TaskId) -> Result<TaskDetail, CommandError> {
        match self.request(RequestBody::ReadTask { task }).await? {
            ResponseBody::Task { task } => Ok(*task),
            other => Err(unexpected(&other)),
        }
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

    async fn request(&self, body: RequestBody) -> Result<ResponseBody, CommandError> {
        let (reply, rx) = oneshot::channel();
        self.commands
            .send(Cmd::Request { body, reply })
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

fn unexpected(body: &ResponseBody) -> CommandError {
    CommandError::Server {
        code: ErrorCode::Internal,
        message: format!("the server answered with an unexpected response: {body:?}"),
    }
}

static KEYS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

// ---- The connection task ----------------------------------------------------

enum Cmd {
    Request {
        body: RequestBody,
        reply: oneshot::Sender<Result<ResponseBody, CommandError>>,
    },
    Subscribe {
        key: u64,
        kind: Kind,
        views: Views,
    },
    Unsubscribe(u64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Shell,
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

/// Opens the socket, starting a server when allowed, and says hello.
async fn open(
    options: &ConnectOptions,
    may_start: bool,
) -> Result<(UnixStream, ServerHello), ConnectError> {
    let unreachable = |reason: String| ConnectError::Unreachable {
        socket: options.socket.clone(),
        reason,
    };
    let mut stream = match UnixStream::connect(&options.socket).await {
        Ok(stream) => stream,
        Err(e) if may_start && options.autostart.is_some() && absent(&e) => {
            let autostart = options.autostart.as_ref().expect("checked above");
            autostart
                .spawn()
                .map_err(|e| unreachable(format!("starting a server failed: {e}")))?;
            let until = Instant::now() + STARTUP;
            loop {
                sleep(Duration::from_millis(50)).await;
                match UnixStream::connect(&options.socket).await {
                    Ok(stream) => break stream,
                    Err(e) if Instant::now() > until => {
                        return Err(unreachable(format!(
                            "the server started but its socket did not open: {e}"
                        )));
                    }
                    Err(_) => {}
                }
            }
        }
        Err(e) => return Err(unreachable(e.to_string())),
    };
    let hello = ClientFrame::Hello(ClientHello {
        protocol: PROTOCOL_VERSION,
        client: options.name.clone(),
    });
    codec::write(&mut stream, &hello)
        .await
        .map_err(|e| unreachable(e.to_string()))?;
    loop {
        let frame = timeout(HELLO, codec::read::<ServerFrame>(&mut stream))
            .await
            .map_err(|_| unreachable("the server did not answer hello".to_owned()))?
            .map_err(|e| unreachable(e.to_string()))?;
        match frame {
            Some(Decoded::Frame(ServerFrame::Hello(hello))) => return Ok((stream, hello)),
            Some(Decoded::Frame(ServerFrame::Error(e))) => {
                return Err(ConnectError::Refused {
                    code: e.code,
                    message: e.message,
                });
            }
            Some(_) => {}
            None => return Err(unreachable("the server closed the connection".to_owned())),
        }
    }
}

fn absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}

struct Conn {
    subs: HashMap<u64, Sub>,
    pending: HashMap<CallId, Pending>,
    next_call: u64,
    next_wire: u64,
    log_id: Option<LogId>,
}

enum Pending {
    Request(oneshot::Sender<Result<ResponseBody, CommandError>>),
    Subscribe(u64),
    Ignore,
}

async fn run(
    options: ConnectOptions,
    stream: UnixStream,
    hello: ServerHello,
    status: watch::Sender<Status>,
    mut inbox: mpsc::UnboundedReceiver<Cmd>,
) {
    let mut conn = Conn {
        subs: HashMap::new(),
        pending: HashMap::new(),
        next_call: 0,
        next_wire: 0,
        log_id: None,
    };
    let mut next = Some((stream, hello));
    let mut failures: u32 = 0;
    loop {
        let reason = if let Some((stream, hello)) = next.take() {
            let _ = status.send(Status::Connected {
                server: hello.server.clone(),
                log_id: hello.log_id,
                role: hello.role,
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

    async fn serve(
        &mut self,
        stream: UnixStream,
        hello: &ServerHello,
        inbox: &mut mpsc::UnboundedReceiver<Cmd>,
    ) -> Ended {
        // A mirror from another log, or from past this log's end, is not
        // this server's state.
        if self.log_id.is_some_and(|id| id != hello.log_id) {
            for sub in self.subs.values() {
                sub.views.clear();
            }
        }
        self.log_id = Some(hello.log_id);
        for sub in self.subs.values() {
            if sub.views.sequence() > hello.high_water {
                sub.views.clear();
            }
        }
        let heartbeat = heartbeat(hello);
        let silence = heartbeat * 3;
        let (mut reader, mut writer) = stream.into_split();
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
        let keys: Vec<u64> = self.subs.keys().copied().collect();
        for key in keys {
            self.send_subscribe(key, &mut out);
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
            Cmd::Request { body, reply } => {
                let id = self.call();
                self.pending.insert(id, Pending::Request(reply));
                out.push(ClientFrame::Request(RequestFrame { id, body }));
            }
            Cmd::Subscribe { key, kind, views } => {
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
        }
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
            Kind::Shell => (Target::Shell, None),
            Kind::Thread(thread) => (
                Target::Thread { thread },
                sub.views
                    .has_mirror()
                    .then(|| sub.views.sequence())
                    .flatten(),
            ),
        };
        self.pending.insert(id, Pending::Subscribe(key));
        out.push(ClientFrame::Request(RequestFrame {
            id,
            body: RequestBody::Subscribe {
                subscription: wire,
                target,
                after,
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
                Some(Pending::Subscribe(key)) => {
                    if let (Some(sub), ResponseBody::Subscribed { resumed: true }) =
                        (self.subs.get(&key), &response.body)
                    {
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
                    Some(Pending::Subscribe(key)) => {
                        if let Some(sub) = self.subs.get_mut(&key) {
                            sub.wire = None;
                            sub.views.set_sync(SyncState::Failed(message));
                        }
                    }
                    Some(Pending::Ignore) | None => {}
                }
            }
            ServerFrame::Snapshot(snapshot) => self.snapshot(&snapshot, out),
            ServerFrame::Event(event) => self.event(&event, out),
            ServerFrame::Delta(delta) => self.delta(&delta, out),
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
    use super::*;

    #[test]
    fn backoff_is_capped_and_grows() {
        assert!(backoff(1) <= Duration::from_millis(200));
        assert!(backoff(20) <= MAX_BACKOFF);
        assert!(backoff(20) >= MAX_BACKOFF / 2);
    }

    #[test]
    fn command_ids_are_version_7() {
        assert_eq!(command_id().as_uuid().get_version_num(), 7);
    }
}
