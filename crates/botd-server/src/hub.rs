//! Fan-out: one task folds the whole log in sequence order and serves every
//! subscription from that fold.
//!
//! The hub listens for committed events before it reads the log, so nothing
//! committed between the two is lost. It owns every subscription, so a
//! snapshot and the events after it are taken from one state with nothing
//! in between. Each connection has a bounded queue. A subscription whose
//! queue is full is dropped and the client told to resynchronize, so a slow
//! client costs the server a fixed amount and never holds up the others.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use botd_domain::{
    ApplyOutcome, Delta, Event, EventFilter, ItemId, ItemResult, ReadModel, RecordedEvent,
    Sequence, StreamId, StreamVersion, TaskId, ThreadEvent, ThreadId, ThreadStream,
};
use botd_engine::{Engine, EngineError};
use botd_protocol::{
    DeltaFrame, ErrorCode, EventBody, EventFrame, MAX_FRAME, Presence, ResponseBody, ResyncReason,
    ServerFrame, ShellEvent, SnapshotBody, SnapshotFrame, SubscriptionId, Target, TaskDetail,
    ThreadRecord, ThreadSnapshot,
};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, mpsc, oneshot, watch};

use crate::notify::{self, Router};
use crate::summary::Shell;

/// How many frames wait for one connection before its subscriptions are
/// dropped.
pub(crate) const OUTBOX_FRAMES: usize = 1024;

/// How many ephemeral frames a subscription may hold credit for.
const MAX_CREDIT: u32 = 4096;

/// How many events one read of the log takes.
const PAGE: usize = 512;

/// The most settled turns a thread snapshot carries.
const WINDOW_TURNS: usize = 64;

/// The size a thread snapshot aims for. One that holds only the turns that
/// are not over may be larger, up to [`ROOM`].
const SNAPSHOT_BUDGET: usize = 1024 * 1024;

/// The largest body a frame may carry, leaving room for its envelope.
pub(crate) const ROOM: usize = MAX_FRAME as usize - 64 * 1024;

/// What a request to the hub got: a response body, or an error.
pub(crate) type Answer = Result<ResponseBody, (ErrorCode, String)>;

/// A connection, as the hub knows it.
pub(crate) type ConnId = u64;

/// A connection's bounded outgoing queue, and the subscriptions it must be
/// told to take again.
#[derive(Clone)]
pub(crate) struct Outbox {
    pub(crate) management: bool,
    frames: mpsc::Sender<ServerFrame>,
    resync: Lost,
}

/// The subscriptions a connection must be told to take again, and why.
#[derive(Clone, Default)]
pub(crate) struct Lost(Arc<(Mutex<Vec<Resync>>, Notify)>);

/// A subscription to tell to start again, and why.
pub(crate) type Resync = (SubscriptionId, ResyncReason);

/// The connection's end of its [`Outbox`].
pub(crate) struct Inbox {
    pub(crate) frames: mpsc::Receiver<ServerFrame>,
    pub(crate) lost: Lost,
}

impl Outbox {
    pub(crate) fn new(management: bool) -> (Self, Inbox) {
        let (tx, rx) = mpsc::channel(OUTBOX_FRAMES);
        let lost = Lost::default();
        (
            Self {
                management,
                frames: tx,
                resync: lost.clone(),
            },
            Inbox { frames: rx, lost },
        )
    }

    /// Queues a frame unless the queue is full or closed.
    pub(crate) fn offer(&self, frame: ServerFrame) -> bool {
        self.frames.try_send(frame).is_ok()
    }

    /// Queues a frame, waiting for room. For answers to the connection's
    /// own requests, which it stops sending while it waits.
    pub(crate) async fn send(&self, frame: ServerFrame) {
        let _ = self.frames.send(frame).await;
    }

    /// Tells the connection to resynchronize `subscription`, outside the
    /// queue so it always gets through.
    pub(crate) fn lose(&self, subscription: SubscriptionId, reason: ResyncReason) {
        self.resync.push(subscription, reason);
    }
}

impl Lost {
    pub(crate) fn push(&self, subscription: SubscriptionId, reason: ResyncReason) {
        let (lost, wake) = &*self.0;
        lost.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((subscription, reason));
        wake.notify_one();
    }

    /// Waits until a subscription is lost, then takes every lost one.
    pub(crate) async fn take(&self) -> Vec<Resync> {
        let (lost, wake) = &*self.0;
        loop {
            let taken = std::mem::take(
                &mut *lost
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            if !taken.is_empty() {
                return taken;
            }
            wake.notified().await;
        }
    }
}

/// What connections ask of the hub.
pub(crate) enum Msg {
    Contacts {
        address: Option<botd_domain::Address>,
        reply: oneshot::Sender<Answer>,
    },
    Subscribe {
        conn: ConnId,
        outbox: Outbox,
        subscription: SubscriptionId,
        target: Target,
        after: Option<Sequence>,
        reply: oneshot::Sender<Answer>,
    },
    Unsubscribe {
        conn: ConnId,
        subscription: SubscriptionId,
        reply: oneshot::Sender<Answer>,
    },
    /// Ends a subscription whose frame the connection could not write.
    Drop {
        conn: ConnId,
        subscription: SubscriptionId,
    },
    LocalThread {
        thread: ThreadId,
        reply: oneshot::Sender<bool>,
    },
    ItemOutput {
        thread: ThreadId,
        item: ItemId,
        reply: oneshot::Sender<Option<ItemResult>>,
    },
    /// One task in full, as the hub's fold has it.
    ReadTask {
        task: TaskId,
        reply: oneshot::Sender<Option<TaskDetail>>,
    },
    Credit {
        conn: ConnId,
        subscription: SubscriptionId,
        frames: u32,
    },
    Disconnect {
        conn: ConnId,
    },
    /// A front end says whether it is in use.
    Presence {
        conn: ConnId,
        outbox: Outbox,
        presence: Presence,
        viewing: Option<ThreadId>,
    },
    /// A connection registers as a notifier, or with `None` stops being one.
    Notifier {
        conn: ConnId,
        outbox: Outbox,
        events: Option<EventFilter>,
    },
}

struct Sub {
    id: SubscriptionId,
    outbox: Outbox,
    target: Target,
    /// The sequence of the last frame the subscription delivered, or of
    /// its snapshot or resume point.
    last: Option<Sequence>,
    credits: u32,
}

struct Hub {
    homes: std::path::PathBuf,
    engine: Engine,
    model: ReadModel,
    shell: Shell,
    /// A later local event cannot make earlier peer content safe to replay.
    restricted: HashSet<ThreadId>,
    subs: HashMap<(ConnId, SubscriptionId), Sub>,
    /// Where a notification goes. What the hub reads at start is history,
    /// and notifies nobody.
    router: Router,
}

/// Starts the hub. Returns once it has folded the log, with the task, which
/// ends when every sender is dropped.
pub(crate) async fn start(
    homes: std::path::PathBuf,
    engine: Engine,
    settings: watch::Receiver<notify::Settings>,
) -> Result<(mpsc::UnboundedSender<Msg>, tokio::task::JoinHandle<()>), EngineError> {
    let committed = engine.subscribe();
    let deltas = engine.subscribe_deltas();
    let mut hub = Hub {
        homes,
        router: Router::new(engine.clone(), settings),
        engine,
        model: ReadModel::default(),
        shell: Shell::default(),
        restricted: HashSet::new(),
        subs: HashMap::new(),
    };
    hub.catch_up(false).await?;
    let (tx, rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(hub.run(rx, committed, deltas));
    Ok((tx, task))
}

impl Hub {
    async fn run(
        mut self,
        mut inbox: mpsc::UnboundedReceiver<Msg>,
        mut committed: tokio::sync::broadcast::Receiver<Arc<[RecordedEvent]>>,
        mut deltas: tokio::sync::broadcast::Receiver<Delta>,
    ) {
        loop {
            tokio::select! {
                biased;
                batch = committed.recv() => match batch {
                    Ok(batch) => self.fold(&batch).await,
                    Err(RecvError::Lagged(_)) => self.catch_up_logged().await,
                    Err(RecvError::Closed) => return,
                },
                msg = inbox.recv() => match msg {
                    Some(msg) => self.handle(msg).await,
                    None => return,
                },
                delta = deltas.recv() => match delta {
                    Ok(delta) => self.delta(&delta),
                    // Deltas are best effort; the settled item follows.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                },
            }
        }
    }

    fn next(&self) -> Sequence {
        Sequence(self.model.sequence().map_or(1, |s| s.0 + 1))
    }

    /// Folds a published batch. Batches of different streams can arrive
    /// out of order; a gap is read from the log, where it is durable.
    async fn fold(&mut self, batch: &[RecordedEvent]) {
        for event in batch {
            if event.sequence < self.next() {
                continue;
            }
            if event.sequence > self.next() {
                self.catch_up_logged().await;
                continue;
            }
            self.apply(event, true);
        }
    }

    async fn catch_up_logged(&mut self) {
        if let Err(error) = self.catch_up(true).await {
            tracing::error!(%error, "the hub could not read the log");
        }
    }

    /// Folds everything the log holds after the hub's sequence. What it
    /// folds is `live`, and notifies, unless it is the history the hub reads
    /// at start.
    async fn catch_up(&mut self, live: bool) -> Result<(), EngineError> {
        loop {
            let after = self.model.sequence();
            let page = self
                .engine
                .read(move |r| r.events_after(after, PAGE))
                .await?;
            if page.is_empty() {
                return Ok(());
            }
            for event in &page {
                if !self.apply(event, live) {
                    // Reading on would read the same page again forever.
                    return Ok(());
                }
            }
        }
    }

    fn restricts(&self, id: ThreadId, event: &ThreadEvent, recorded: &RecordedEvent) -> bool {
        if recorded
            .origin
            .as_ref()
            .is_some_and(botd_domain::Origin::carries_foreign_work)
        {
            return true;
        }
        let Some(thread) = self.model.thread(id) else {
            return false;
        };
        let role = thread.role();
        let Some(bot) = role.bot().and_then(|bot| self.model.bot(bot)) else {
            return false;
        };
        let source = match event {
            ThreadEvent::InboxQueued { source, .. } => source.task(),
            ThreadEvent::TurnQueued { turn, .. } => {
                thread.carried_source(*turn).and_then(|s| s.task())
            }
            _ => None,
        };
        role.task()
            .into_iter()
            .chain(source)
            .any(|task| bot.task(task).is_some_and(|t| t.peer_command().is_some()))
    }

    /// Folds one event and publishes what it changed. `false` when the
    /// event does not follow its stream, which the hub cannot get past.
    fn apply(&mut self, event: &RecordedEvent, live: bool) -> bool {
        match self.model.apply(event) {
            ApplyOutcome::Applied | ApplyOutcome::Ignored(_) => {}
            ApplyOutcome::AlreadyApplied => return true,
            ApplyOutcome::Gap => {
                tracing::error!(sequence = event.sequence.0, "the log has a gap in a stream");
                return false;
            }
        }
        if let Event::Thread {
            thread,
            event: fact,
        } = &event.event
        {
            if self.restricted.contains(thread) {
                return true;
            }
            if self.restricts(*thread, fact, event) {
                self.restricted.insert(*thread);
                self.subs.retain(|_, sub| {
                    let remove = matches!(sub.target, Target::Thread {thread: id} if id == *thread);
                    if remove {
                        sub.outbox.lose(sub.id, ResyncReason::Behind);
                    }
                    !remove
                });
                return true;
            }
        }
        let update = self
            .shell
            .update(&self.model, &event.event, event.recorded_at);
        if live {
            for notice in notify::notices(&self.model, event, &update) {
                self.router.notify(notice);
            }
        }
        let shell = (!update.changes.is_empty()).then_some(ShellEvent {
            changes: update.changes,
        });
        let thread = match &event.event {
            Event::Thread { thread, event: e } => Some((*thread, e)),
            Event::Project { .. } | Event::Bot { .. } => None,
        };
        // Built and measured once, for the first subscriber that wants it.
        let mut shell_body = None;
        let mut sessions = None;
        let mut thread_body = None;
        let mut lost = Vec::new();
        for (key, sub) in &mut self.subs {
            let body = match (&sub.target, thread) {
                (Target::Shell, _) if !sub.outbox.management => {
                    let Some(changes) = shell.as_ref() else {
                        continue;
                    };
                    let filtered = sessions
                        .get_or_insert_with(|| self.shell.session_changes(changes, &self.homes));
                    if filtered.changes.is_empty() {
                        continue;
                    }
                    fits(filtered).then(|| EventBody::Shell(filtered.clone()))
                }
                (Target::Shell, _) if shell.is_some() => shell_body
                    .get_or_insert_with(|| {
                        let shell = shell.clone().expect("checked above");
                        fits(&shell).then_some(EventBody::Shell(shell))
                    })
                    .clone(),
                (Target::Thread { thread: want }, Some((id, e))) if *want == id => thread_body
                    .get_or_insert_with(|| {
                        thread_record(event, e).map(|r| EventBody::Thread(Box::new(r)))
                    })
                    .clone(),
                _ => continue,
            };
            let Some(body) = body else {
                tracing::warn!(
                    sequence = event.sequence.0,
                    "an event is too large for a frame; its subscribers start again"
                );
                lost.push((*key, ResyncReason::TooLarge));
                continue;
            };
            if !deliver(sub, event.sequence, body) {
                lost.push((*key, ResyncReason::Behind));
            }
        }
        self.drop_lost(&lost);
        true
    }

    fn drop_lost(&mut self, lost: &[((ConnId, SubscriptionId), ResyncReason)]) {
        for (key, reason) in lost {
            if let Some(sub) = self.subs.remove(key) {
                sub.outbox.lose(key.1, *reason);
            }
        }
    }

    fn delta(&mut self, delta: &Delta) {
        if self.restricted.contains(&delta.thread) {
            return;
        }
        for sub in self.subs.values_mut() {
            let wanted = matches!(sub.target, Target::Thread { thread } if thread == delta.thread);
            if wanted && sub.credits > 0 {
                let frame = ServerFrame::Delta(DeltaFrame {
                    subscription: sub.id,
                    delta: delta.clone(),
                });
                // A full queue drops the delta, never the subscription.
                if sub.outbox.offer(frame) {
                    sub.credits -= 1;
                }
            }
        }
    }

    fn contacts(&self, address: Option<&botd_domain::Address>) -> Vec<botd_protocol::ContactEntry> {
        if address.is_some_and(|a| a.daemon_name() != self.engine.identity().daemon()) {
            return Vec::new();
        }
        self.engine
            .contact_bots(address.map(botd_domain::Address::name))
            .into_iter()
            .filter_map(|(id, name, icon)| {
                use botd_config::value::Avatar;
                use botd_protocol::ContactAvatar;
                let bot = self.model.bot(id)?;
                if bot.is_removed() || bot.name() != &name {
                    return None;
                }
                let standing_thread = bot.standing().map(|s| s.thread).filter(|thread| {
                    !self.restricted.contains(thread)
                        && self.model.thread(*thread).is_some_and(|t| {
                            t.role().standing_bot() == Some(id) && !t.is_archived()
                        })
                });
                Some(botd_protocol::ContactEntry {
                    avatar: icon.map(|id| match id {
                        Avatar::Orbit => ContactAvatar::Orbit,
                        Avatar::Bounce => ContactAvatar::Bounce,
                        Avatar::Blink => ContactAvatar::Blink,
                    }),
                    id,
                    name,
                    standing_thread,
                })
            })
            .collect()
    }

    async fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Contacts { address, reply } => {
                let entries = self.contacts(address.as_ref());
                let _ = reply.send(Ok(ResponseBody::Contacts { entries }));
            }
            Msg::Subscribe {
                conn,
                outbox,
                subscription,
                target,
                after,
                reply,
            } => {
                let answer = if self.subs.contains_key(&(conn, subscription)) {
                    Err((
                        ErrorCode::SubscriptionExists,
                        "the subscription id is in use".to_owned(),
                    ))
                } else {
                    self.subscribe(conn, &outbox, subscription, target, after)
                        .await
                };
                let _ = reply.send(answer);
            }
            Msg::Unsubscribe {
                conn,
                subscription,
                reply,
            } => {
                let answer = match self.subs.remove(&(conn, subscription)) {
                    Some(_) => Ok(ResponseBody::Unsubscribed),
                    None => Err((
                        ErrorCode::UnknownSubscription,
                        "no subscription has this id".to_owned(),
                    )),
                };
                let _ = reply.send(answer);
            }
            Msg::Drop { conn, subscription } => {
                self.subs.remove(&(conn, subscription));
            }
            Msg::LocalThread { thread, reply } => {
                let _ = reply.send(!self.restricted.contains(&thread));
            }
            Msg::ItemOutput {
                thread,
                item,
                reply,
            } => {
                let result = self
                    .model
                    .thread(thread)
                    .filter(|_| !self.restricted.contains(&thread))
                    .and_then(|t| t.item(item))
                    .and_then(|i| i.result())
                    .cloned();
                let _ = reply.send(result);
            }
            Msg::ReadTask { task, reply } => {
                let _ = reply.send(self.shell.task_detail(&self.model, task));
            }
            Msg::Credit {
                conn,
                subscription,
                frames,
            } => {
                if let Some(sub) = self.subs.get_mut(&(conn, subscription)) {
                    sub.credits = sub.credits.saturating_add(frames).min(MAX_CREDIT);
                }
            }
            Msg::Disconnect { conn } => {
                self.subs.retain(|(c, _), _| *c != conn);
                self.router.disconnect(conn);
            }
            Msg::Presence {
                conn,
                outbox,
                presence,
                viewing,
            } => self.router.report(conn, outbox, presence, viewing),
            Msg::Notifier {
                conn,
                outbox,
                events,
            } => self.router.register(conn, outbox, events),
        }
    }

    /// Starts a subscription: queues its snapshot, or the events after
    /// `after`, and registers it. The answer goes back to the connection,
    /// which sends it however full its queue is.
    async fn subscribe(
        &mut self,
        conn: ConnId,
        outbox: &Outbox,
        subscription: SubscriptionId,
        target: Target,
        after: Option<Sequence>,
    ) -> Answer {
        if let Target::Thread { thread } = target
            && self.restricted.contains(&thread)
        {
            return Err((ErrorCode::Forbidden, "thread access denied".into()));
        }
        let high = self.model.sequence();
        let mut sub = Sub {
            id: subscription,
            outbox: outbox.clone(),
            target,
            last: high,
            credits: 0,
        };
        let too_large = |what: &str| {
            tracing::warn!(?target, "{what} is too large for a frame");
            Err((
                ErrorCode::TooLarge,
                format!("{what} does not fit in one frame"),
            ))
        };
        let snapshot = |body| {
            ServerFrame::Snapshot(SnapshotFrame {
                subscription,
                sequence: high,
                body,
            })
        };
        let resumed = match (target, after.filter(|a| high.is_some_and(|h| *a <= h))) {
            // The shell keeps no history to resume from.
            (Target::Shell, _) => {
                let shell = if outbox.management {
                    self.shell.snapshot()
                } else {
                    self.shell.sessions(&self.homes)
                };
                if !fits(&shell) {
                    return too_large("the shell");
                }
                if !outbox.offer(snapshot(SnapshotBody::Shell(shell))) {
                    outbox.lose(subscription, ResyncReason::Behind);
                    return Ok(ResponseBody::Subscribed { resumed: false });
                }
                false
            }
            (Target::Thread { thread }, Some(after)) => {
                sub.last = Some(after);
                let events = self
                    .thread_events(thread, after, high)
                    .await
                    .map_err(|e| (ErrorCode::Unavailable, e.to_string()))?;
                for (sequence, record) in events {
                    let Some(body) = record.map(|r| EventBody::Thread(Box::new(r))) else {
                        outbox.lose(subscription, ResyncReason::TooLarge);
                        return Ok(ResponseBody::Subscribed { resumed: true });
                    };
                    if !deliver(&mut sub, sequence, body) {
                        outbox.lose(subscription, ResyncReason::Behind);
                        return Ok(ResponseBody::Subscribed { resumed: true });
                    }
                }
                true
            }
            (Target::Thread { thread }, None) => {
                let stream = self
                    .model
                    .thread_stream(thread)
                    .cloned()
                    .unwrap_or_else(|| ThreadStream::new(thread));
                let Some(window) = window(&stream) else {
                    return too_large("the thread's unfinished turns");
                };
                if !outbox.offer(snapshot(SnapshotBody::Thread(Box::new(window)))) {
                    outbox.lose(subscription, ResyncReason::Behind);
                    return Ok(ResponseBody::Subscribed { resumed: false });
                }
                false
            }
        };
        self.subs.insert((conn, subscription), sub);
        Ok(ResponseBody::Subscribed { resumed })
    }

    /// A thread's events after `after` up to `through`, in version order,
    /// each `None` when it does not fit in a frame.
    async fn thread_events(
        &self,
        thread: ThreadId,
        after: Sequence,
        through: Option<Sequence>,
    ) -> Result<Vec<(Sequence, Option<ThreadRecord>)>, EngineError> {
        let Some(through) = through else {
            return Ok(Vec::new());
        };
        let mut events = Vec::new();
        let mut version = StreamVersion::default();
        loop {
            let page = self
                .engine
                .read(move |r| r.stream_events(StreamId::Thread(thread), version, PAGE))
                .await?;
            let Some(last) = page.last() else {
                return Ok(events);
            };
            version = last.version;
            for recorded in &page {
                if recorded.sequence > through {
                    return Ok(events);
                }
                if recorded.sequence <= after {
                    continue;
                }
                if let Event::Thread { event, .. } = &recorded.event {
                    events.push((recorded.sequence, thread_record(recorded, event)));
                }
            }
        }
    }
}

/// The largest window of `stream` that fits: up to [`WINDOW_TURNS`]
/// settled turns within [`SNAPSHOT_BUDGET`], or only the turns that are not
/// over within [`ROOM`]. `None` when not even those fit.
fn window(stream: &ThreadStream) -> Option<ThreadSnapshot> {
    let mut turns = WINDOW_TURNS;
    loop {
        let mut window = stream.window(turns);
        window.strip_output_bodies();
        let snapshot = ThreadSnapshot { stream: window };
        let size = size(&snapshot);
        if size <= SNAPSHOT_BUDGET || (turns == 0 && size <= ROOM) {
            return Some(snapshot);
        }
        if turns == 0 {
            return None;
        }
        turns /= 2;
    }
}

/// A thread event as subscribers get it: whole when it fits in a frame,
/// else without its output body, else `None`.
fn thread_record(recorded: &RecordedEvent, event: &ThreadEvent) -> Option<ThreadRecord> {
    let mut record = ThreadRecord {
        version: recorded.version,
        command: recorded.command,
        recorded_at: recorded.recorded_at,
        origin: recorded.origin.clone(),
        event: Some(event.clone()),
        output_elided: false,
    };
    if fits(&record) {
        return Some(record);
    }
    if let Some(
        ThreadEvent::ItemRecorded {
            outcome: Some(outcome),
            ..
        }
        | ThreadEvent::ItemClosed { outcome, .. },
    ) = &mut record.event
        && let Some(result) = &mut outcome.result
    {
        result.clear_output();
        record.output_elided = true;
    }
    fits(&record).then_some(record)
}

fn size(value: &impl serde::Serialize) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |v| v.len())
}

fn fits(value: &impl serde::Serialize) -> bool {
    size(value) <= ROOM
}

/// Queues an event frame for `sub`. `false` when its queue is full.
fn deliver(sub: &mut Sub, sequence: Sequence, body: EventBody) -> bool {
    let frame = ServerFrame::Event(EventFrame {
        subscription: sub.id,
        sequence,
        previous: sub.last,
        body,
    });
    if sub.outbox.offer(frame) {
        sub.last = Some(sequence);
        true
    } else {
        false
    }
}
