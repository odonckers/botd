//! Telling the person what waits on them.
//!
//! The hub hands every notification its fold causes to one task, which holds
//! what the front ends report about their use and decides where each goes:
//! the front ends in use, else the ones registered as notifiers
//! ([`route`]), else the configured notifiers in order ([`deliver`]). The
//! configured notifiers run on tasks of their own, so a slow script never
//! delays the hub, a turn or an answer. The rules are in
//! `docs/specs/wire/notifications.md`.

mod deliver;
mod route;
mod source;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use botd_config::Config;
use botd_config::value::{NotificationEvent, Notifier};
use botd_domain::{StepKind, ThreadId};
use botd_engine::Engine;
use botd_protocol::{Notification, NotificationFrame, NotifiedEvent, Presence, ServerFrame};
use serde_json::json;
use tokio::sync::mpsc;
use tokio::task::{JoinHandle, JoinSet};

use crate::hub::{ConnId, Outbox};
use route::{Front, Registered, Routed};
pub(crate) use source::Watch;

/// How many deliveries to configured notifiers may be in flight. A notification
/// that finds them all taken is recorded as failed.
const IN_FLIGHT: usize = 32;

/// What the server reads from `[notify]`.
#[derive(Clone)]
pub(crate) struct Settings {
    events: BTreeSet<NotifiedEvent>,
    idle_after: Duration,
    notifiers: Arc<Vec<Notifier>>,
}

impl Settings {
    pub(crate) fn of(config: &Config) -> Self {
        Self {
            events: config.notify.events.iter().map(|e| event(*e)).collect(),
            idle_after: config.notify.idle_after.get(),
            notifiers: Arc::new(config.notify.notifiers.0.clone()),
        }
    }
}

const fn event(e: NotificationEvent) -> NotifiedEvent {
    match e {
        NotificationEvent::Decision => NotifiedEvent::Decision,
        NotificationEvent::TaskFinished => NotifiedEvent::TaskFinished,
        NotificationEvent::TaskFailed => NotifiedEvent::TaskFailed,
        NotificationEvent::TurnFinished => NotifiedEvent::TurnFinished,
        NotificationEvent::TurnFailed => NotifiedEvent::TurnFailed,
    }
}

/// What the rest of the server tells the notifier.
pub(crate) enum Msg {
    Report {
        conn: ConnId,
        outbox: Outbox,
        presence: Presence,
        viewing: Option<ThreadId>,
    },
    Register {
        conn: ConnId,
        outbox: Outbox,
        events: Option<Vec<NotifiedEvent>>,
    },
    Unregister {
        conn: ConnId,
    },
    Disconnect {
        conn: ConnId,
    },
    Notice(Notification),
    Reload(Settings),
    /// The server is shutting down.
    Stop,
}

/// A way to reach the notifier.
#[derive(Clone)]
pub(crate) struct Handle(mpsc::UnboundedSender<Msg>);

impl Handle {
    pub(crate) fn send(&self, msg: Msg) {
        let _ = self.0.send(msg);
    }
}

/// Starts the notifier. It ends on `Msg::Stop`, or when every handle is gone.
pub(crate) fn start(engine: Engine, settings: Settings) -> (Handle, JoinHandle<()>) {
    start_with(engine, settings, deliver::Env::of_process())
}

fn start_with(engine: Engine, settings: Settings, env: deliver::Env) -> (Handle, JoinHandle<()>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(run(engine, settings, env, rx));
    (Handle(tx), task)
}

async fn run(
    engine: Engine,
    mut settings: Settings,
    env: deliver::Env,
    mut inbox: mpsc::UnboundedReceiver<Msg>,
) {
    let mut fronts: BTreeMap<ConnId, Front<Outbox>> = BTreeMap::new();
    let mut deliveries = JoinSet::new();
    loop {
        tokio::select! {
            msg = inbox.recv() => {
                let Some(msg) = msg else { return };
                match msg {
                    Msg::Report { conn, outbox, presence, viewing } => {
                        let front = fronts.entry(conn).or_insert_with(|| fresh(outbox.clone()));
                        front.outbox = outbox;
                        front.presence = presence;
                        front.since = Instant::now();
                        front.viewing = viewing;
                    }
                    Msg::Register { conn, outbox, events } => {
                        let front = fronts.entry(conn).or_insert_with(|| fresh(outbox.clone()));
                        front.outbox = outbox;
                        front.registered = events.map_or(Registered::All, |e| Registered::Only(e.into_iter().collect()));
                    }
                    Msg::Unregister { conn } => {
                        if let Some(front) = fronts.get_mut(&conn) {
                            front.registered = Registered::No;
                        }
                    }
                    Msg::Disconnect { conn } => {
                        fronts.remove(&conn);
                    }
                    Msg::Reload(next) => settings = next,
                    Msg::Stop => return,
                    Msg::Notice(n) => {
                        if settings.events.contains(&n.event) {
                            notify(&engine, &settings, &env, &fronts, &mut deliveries, n);
                        }
                    }
                }
            }
            Some(_) = deliveries.join_next(), if !deliveries.is_empty() => {}
        }
    }
}

fn fresh(outbox: Outbox) -> Front<Outbox> {
    Front {
        presence: Presence::Idle,
        since: Instant::now(),
        viewing: None,
        registered: Registered::No,
        outbox,
    }
}

/// Sends one notification where it goes.
fn notify(
    engine: &Engine,
    settings: &Settings,
    env: &deliver::Env,
    fronts: &BTreeMap<ConnId, Front<Outbox>>,
    deliveries: &mut JoinSet<()>,
    n: Notification,
) {
    let frame = ServerFrame::Notification(NotificationFrame {
        notification: n.clone(),
    });
    let routed = route::route(
        fronts,
        &n,
        Instant::now(),
        settings.idle_after,
        |_, outbox| outbox.offer(frame.clone()),
    );
    match routed {
        Routed::InUse(to) => record_sent(engine, &n, "front_end", to.len()),
        Routed::Registered(to) => record_sent(engine, &n, "registered", to.len()),
        Routed::Unclaimed => {
            if deliveries.len() >= IN_FLIGHT {
                record_failed(
                    engine,
                    &n,
                    "too many notifications are waiting for notifiers",
                );
                return;
            }
            let (engine, settings, env) = (engine.clone(), settings.clone(), env.clone());
            deliveries.spawn(async move { chain(&engine, &settings, &env, &n).await });
        }
    }
}

/// Tries the configured notifiers in order until one succeeds.
async fn chain(engine: &Engine, settings: &Settings, env: &deliver::Env, n: &Notification) {
    let mut tried = 0;
    for notifier in settings.notifiers.iter() {
        let takes = notifier
            .events
            .as_ref()
            .is_none_or(|events| events.iter().any(|e| event(*e) == n.event));
        if !takes {
            continue;
        }
        tried += 1;
        let kind = deliver::name(&notifier.kind);
        match deliver::deliver(notifier, n, env).await {
            Ok(()) => return record_sent(engine, n, kind, 1),
            Err(why) => record_failed(engine, n, &format!("the {kind} notifier failed: {why}")),
        }
    }
    if tried == 0 {
        record_failed(engine, n, "no notifier takes this event");
    }
}

fn record_sent(engine: &Engine, n: &Notification, route: &str, to: usize) {
    tracing::info!(event = ?n.event, route, to, "notification sent");
    engine.record_daemon_step(
        StepKind::NotifySent,
        format!("sent {:?} to {route}: {}", n.event, n.title),
        json!({ "route": route, "count": to, "notification": n }),
        n.thread,
    );
}

fn record_failed(engine: &Engine, n: &Notification, why: &str) {
    tracing::warn!(event = ?n.event, why, "notification not delivered");
    engine.record_daemon_step(
        StepKind::NotifyFailed,
        format!("{why}: {}", n.title),
        json!({ "why": why, "notification": n }),
        n.thread,
    );
}
