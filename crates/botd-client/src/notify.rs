//! Notifications: what a front end tells the server about itself, and the
//! notifications the server pushes to it. The server routes by presence, so
//! a front end that reports it lets the person be told where they are.

use std::time::Duration;

use botd_domain::{EventFilter, ThreadId};
use botd_protocol::{Notification, Presence, RequestBody};
use tokio::sync::broadcast;
use tokio::time::Instant;

use crate::{Client, Cmd, Status};

/// The least time between two reports of the same focus. The server holds a
/// focus for `notify.idle_after`, at least a second, so this loses none.
const FOCUS_EVERY: Duration = Duration::from_secs(1);

/// How old a focus may be and still be said again on a new connection. The
/// person may have left while the client was away, and the server would
/// count a focus it hears as in use for `notify.idle_after`.
const FOCUS_FRESH: Duration = Duration::from_secs(10);

/// Notifications held for a receiver that has not read them yet.
pub(crate) const BACKLOG: usize = 64;

/// Something the front end tells the server about itself.
#[derive(Clone, Debug)]
pub(crate) enum Tell {
    Presence {
        presence: Presence,
        viewing: Option<ThreadId>,
    },
    Register(EventFilter),
    Unregister,
}

/// What the front end last said, kept to say it again on a new connection.
#[derive(Default)]
pub(crate) struct Told {
    presence: Option<(Presence, Option<ThreadId>, Instant)>,
    registered: Option<EventFilter>,
}

impl Told {
    /// Notes what the front end said, and returns the request that tells
    /// the server, or `None` when it is a repeat the server knows.
    pub(crate) fn note(&mut self, tell: Tell, now: Instant) -> Option<RequestBody> {
        match tell {
            Tell::Presence { presence, viewing } => {
                let repeat = self.presence.is_some_and(|(p, v, at)| {
                    p == presence
                        && v == viewing
                        && (presence != Presence::Focused || now.duration_since(at) < FOCUS_EVERY)
                });
                if repeat {
                    return None;
                }
                self.presence = Some((presence, viewing, now));
                Some(RequestBody::ReportPresence { presence, viewing })
            }
            Tell::Register(events) => {
                let body = RequestBody::RegisterNotifier {
                    events: (&events).into(),
                };
                self.registered = Some(events);
                Some(body)
            }
            Tell::Unregister => {
                self.registered = None;
                Some(RequestBody::UnregisterNotifier)
            }
        }
    }

    /// The requests that give a new connection what the old one had. A focus
    /// that is not fresh is said as idle.
    pub(crate) fn replay(&self, now: Instant) -> Vec<RequestBody> {
        let presence = self.presence.map(|(presence, viewing, at)| {
            let stale = presence == Presence::Focused && now.duration_since(at) > FOCUS_FRESH;
            RequestBody::ReportPresence {
                presence: if stale { Presence::Idle } else { presence },
                viewing,
            }
        });
        let registered = self
            .registered
            .as_ref()
            .map(|events| RequestBody::RegisterNotifier {
                events: events.into(),
            });
        presence.into_iter().chain(registered).collect()
    }
}

impl Client {
    fn tell(&self, tell: Tell) {
        let mut connection = self.status.clone();
        if !matches!(*connection.borrow_and_update(), Status::Connected { .. })
            && !matches!(tell, Tell::Unregister)
        {
            return;
        }
        let _ = self.commands.send(Cmd::Tell(tell, connection));
    }

    /// Tells the server whether this front end is in use. Call it when the
    /// window gains or loses focus, and again on input while focused, since
    /// the server takes a focus that sends nothing for `notify.idle_after`
    /// as idle. `viewing` is the thread the person is looking at, which the
    /// server does not notify them about. Repeats are dropped, and a focus
    /// goes out at most once a second. A new connection starts with the last
    /// report, except that a focus older than ten seconds is said as idle,
    /// since the person may have left while the client was away.
    ///
    /// Only the user's own connection may report; the server refuses it
    /// from an agent or an observer.
    pub fn report_presence(&self, presence: Presence, viewing: Option<ThreadId>) {
        self.tell(Tell::Presence { presence, viewing });
    }

    /// Asks to receive notifications as a notifier, for `events`, whenever
    /// no front end is in use. Read them from [`Client::notifications`].
    /// Kept across reconnects to the same authority. Register while connected.
    pub fn register_notifier(&self, events: EventFilter) {
        self.tell(Tell::Register(events));
    }

    /// Stops receiving notifications as a notifier.
    pub fn unregister_notifier(&self) {
        self.tell(Tell::Unregister);
    }

    /// The notifications the server pushes to this connection: those for a
    /// front end in use, and those for a registered notifier. A receiver
    /// that falls behind by more than 64 loses the oldest.
    pub fn notifications(&self) -> broadcast::Receiver<Notification> {
        self.notices.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presence(presence: Presence) -> Tell {
        Tell::Presence {
            presence,
            viewing: None,
        }
    }

    #[test]
    fn repeats_are_dropped_and_a_focus_is_throttled() {
        let t0 = Instant::now();
        let mut told = Told::default();
        assert!(told.note(presence(Presence::Background), t0).is_some());
        assert!(told.note(presence(Presence::Background), t0).is_none());
        assert!(told.note(presence(Presence::Focused), t0).is_some());
        assert!(told.note(presence(Presence::Focused), t0).is_none());
        let later = t0 + FOCUS_EVERY;
        assert!(told.note(presence(Presence::Focused), later).is_some());
        let thread = ThreadId::from_u128(1);
        let viewing = Tell::Presence {
            presence: Presence::Focused,
            viewing: Some(thread),
        };
        assert!(told.note(viewing, later).is_some());
        assert!(told.note(presence(Presence::Idle), later).is_some());
    }

    #[test]
    fn a_new_connection_hears_what_was_said_but_not_a_stale_focus() {
        let t0 = Instant::now();
        let mut told = Told::default();
        assert_eq!(told.replay(t0).len(), 0);
        told.note(presence(Presence::Focused), t0);
        told.note(Tell::Register(EventFilter::All), t0);
        let said = |presence| RequestBody::ReportPresence {
            presence,
            viewing: None,
        };
        let register = RequestBody::RegisterNotifier { events: None };
        assert_eq!(
            told.replay(t0 + FOCUS_FRESH),
            [said(Presence::Focused), register.clone()]
        );
        assert_eq!(
            told.replay(t0 + FOCUS_FRESH + Duration::from_millis(1)),
            [said(Presence::Idle), register]
        );
        // Input after the reconnect is news again, whatever was replayed.
        assert!(
            told.note(presence(Presence::Focused), t0 + FOCUS_FRESH * 2)
                .is_some()
        );
        told.note(presence(Presence::Background), t0 + FOCUS_FRESH * 3);
        assert_eq!(
            told.replay(t0 + FOCUS_FRESH * 9),
            [
                said(Presence::Background),
                RequestBody::RegisterNotifier { events: None }
            ]
        );
        told.note(Tell::Unregister, t0);
        assert_eq!(told.replay(t0), [said(Presence::Background)]);
    }
}
