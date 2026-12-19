//! Telling the person what waits on them.
//!
//! The hub hands every notification its fold causes to a [`Router`], which
//! holds what the front ends report about their use and decides where each
//! goes: the front ends in use, else the ones registered as notifiers
//! ([`route`]), else the configured notifiers in order ([`deliver`]). The
//! configured notifiers run on tasks of their own, so a slow script never
//! delays the hub, a turn or an answer. The rules are in
//! `docs/specs/wire/notifications.md`.

mod deliver;
mod route;
mod source;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use botd_config::Config;
use botd_config::value::Notifier;
use botd_domain::{EventFilter, StepKind, ThreadId};
use botd_engine::Engine;
use botd_protocol::{Notification, NotificationFrame, Presence, ServerFrame};
use serde_json::json;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::hub::{ConnId, Outbox};
use route::{Front, Routed};
pub(crate) use source::notices;

/// How many deliveries to configured notifiers may be in flight. A notification
/// that finds them all taken is recorded as failed.
const IN_FLIGHT: usize = 32;

/// What the server reads from `[notify]`.
#[derive(Clone)]
pub(crate) struct Settings {
    events: EventFilter,
    idle_after: Duration,
    notifiers: Arc<[Notifier]>,
}

impl Settings {
    pub(crate) fn of(config: &Config) -> Self {
        Self {
            events: EventFilter::Only(config.notify.events.iter().copied().collect()),
            idle_after: config.notify.idle_after.get(),
            notifiers: config.notify.notifiers.0.clone().into(),
        }
    }
}

/// Holds what the front ends report, and sends each notification where it
/// goes. The hub owns it, and calls it from its own task.
pub(crate) struct Router {
    engine: Engine,
    /// The `[notify]` table, which a reload of the configuration replaces.
    settings: watch::Receiver<Settings>,
    env: deliver::Env,
    fronts: BTreeMap<ConnId, Front<Outbox>>,
    deliveries: JoinSet<()>,
}

impl Router {
    pub(crate) fn new(engine: Engine, settings: watch::Receiver<Settings>) -> Self {
        Self {
            engine,
            settings,
            env: deliver::Env::of_process(),
            fronts: BTreeMap::new(),
            deliveries: JoinSet::new(),
        }
    }

    fn front(&mut self, conn: ConnId, outbox: Outbox) -> &mut Front<Outbox> {
        self.fronts
            .entry(conn)
            .or_insert_with(|| Front::new(outbox))
    }

    /// A front end says how it is used.
    pub(crate) fn report(
        &mut self,
        conn: ConnId,
        outbox: Outbox,
        presence: Presence,
        viewing: Option<ThreadId>,
    ) {
        let front = self.front(conn, outbox);
        front.presence = presence;
        front.since = Instant::now();
        front.viewing = viewing;
    }

    /// A connection registers as a notifier for `events`, or stops being one
    /// when that is `None`.
    pub(crate) fn register(&mut self, conn: ConnId, outbox: Outbox, events: Option<EventFilter>) {
        self.front(conn, outbox).registered = events;
    }

    pub(crate) fn disconnect(&mut self, conn: ConnId) {
        self.fronts.remove(&conn);
    }

    /// Sends one notification where it goes.
    pub(crate) fn notify(&mut self, n: Notification) {
        let settings = self.settings.borrow().clone();
        if !settings.events.takes(n.event) {
            return;
        }
        let frame = ServerFrame::Notification(NotificationFrame {
            notification: n.clone(),
        });
        let routed = route::route(
            &self.fronts,
            &n,
            Instant::now(),
            settings.idle_after,
            |_, outbox| outbox.offer(frame.clone()),
        );
        match routed {
            Routed::InUse(to) => record_sent(&self.engine, &n, "front_end", to.len()),
            Routed::Registered(to) => record_sent(&self.engine, &n, "registered", to.len()),
            Routed::Watched => {
                tracing::debug!(event = ?n.event, "the person is looking at the thread");
            }
            Routed::Unclaimed => self.deliver(settings, n),
        }
    }

    /// Hands a notification to the configured notifiers, on a task.
    fn deliver(&mut self, settings: Settings, n: Notification) {
        if settings.notifiers.is_empty() {
            tracing::debug!(event = ?n.event, "no notifier is configured");
            return;
        }
        while self.deliveries.try_join_next().is_some() {}
        if self.deliveries.len() >= IN_FLIGHT {
            record_failed(&self.engine, &n, "too many notifications are waiting", None);
            return;
        }
        let (engine, env) = (self.engine.clone(), self.env.clone());
        self.deliveries
            .spawn(async move { chain(&engine, &settings, &env, &n).await });
    }
}

/// Tries the configured notifiers in order until one succeeds.
async fn chain(engine: &Engine, settings: &Settings, env: &deliver::Env, n: &Notification) {
    let mut tried = false;
    for notifier in settings.notifiers.iter() {
        if !notifier.events.takes(n.event) {
            continue;
        }
        tried = true;
        let kind = notifier.kind.name();
        match deliver::deliver(notifier, n, env).await {
            Ok(()) => return record_sent(engine, n, kind, 1),
            // What a program said, or where a webhook went, is for the
            // server's log. The activity log, which agents read, gets the
            // kind.
            Err(why) => record_failed(
                engine,
                n,
                &format!("the {kind} notifier failed"),
                Some(&why),
            ),
        }
    }
    if !tried {
        record_failed(engine, n, "no notifier takes this event", None);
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

fn record_failed(engine: &Engine, n: &Notification, why: &str, detail: Option<&str>) {
    tracing::warn!(event = ?n.event, why, detail, "notification not delivered");
    engine.record_daemon_step(
        StepKind::NotifyFailed,
        format!("{why}: {}", n.title),
        json!({ "why": why, "notification": n }),
        n.thread,
    );
}
