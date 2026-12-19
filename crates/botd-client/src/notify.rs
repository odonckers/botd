//! Notifications: what a front end tells the server about itself, and the
//! notifications the server pushes to it. The server routes by presence, so
//! a front end that reports it lets the person be told where they are.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use botd_domain::ThreadId;
use botd_protocol::{Notification, NotifiedEvent, Presence};
use tokio::sync::broadcast;

use crate::{Client, Cmd};

/// The least time between two reports of the same focus. The server holds a
/// focus for `notify.idle_after`, at least a second, so this loses none.
const FOCUS_EVERY: Duration = Duration::from_secs(1);

/// Notifications held for a receiver that has not read them yet.
pub(crate) const BACKLOG: usize = 64;

/// The events a registered notifier asked for: `None` is every event.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Registration(pub(crate) Option<Vec<NotifiedEvent>>);

/// What was last reported, for the dedupe.
#[derive(Default)]
pub(crate) struct Reported(Mutex<Option<(Presence, Option<ThreadId>, Instant)>>);

impl Reported {
    /// Whether this report tells the server something it does not know.
    fn is_news(&self, presence: Presence, viewing: Option<ThreadId>) -> bool {
        let mut last = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        let repeat = last.is_some_and(|(p, v, at)| {
            p == presence
                && v == viewing
                && (presence != Presence::Focused || now.duration_since(at) < FOCUS_EVERY)
        });
        if !repeat {
            *last = Some((presence, viewing, now));
        }
        !repeat
    }
}

impl Client {
    /// Tells the server whether this front end is in use. Call it when the
    /// window gains or loses focus, and again on input while focused, since
    /// the server takes a focus that sends nothing for `notify.idle_after`
    /// as idle. `viewing` is the thread the person is looking at, which the
    /// server does not notify them about. Repeats are dropped, and a focus
    /// goes out at most once a second. The report is kept across
    /// reconnects, so the server hears it again on the new connection.
    ///
    /// Only the user's own connection may report; the server refuses it
    /// from an agent or an observer.
    pub fn report_presence(&self, presence: Presence, viewing: Option<ThreadId>) {
        if self.reported.is_news(presence, viewing) {
            let _ = self.commands.send(Cmd::Presence { presence, viewing });
        }
    }

    /// Asks to receive notifications as a notifier, for `events` or every
    /// event when `None`, whenever no front end is in use. Read them from
    /// [`Client::notifications`]. Kept across reconnects.
    pub fn register_notifier(&self, events: Option<Vec<NotifiedEvent>>) {
        let _ = self.commands.send(Cmd::Register(events));
    }

    /// Stops receiving notifications as a notifier.
    pub fn unregister_notifier(&self) {
        let _ = self.commands.send(Cmd::Unregister);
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

    #[test]
    fn repeats_are_dropped_and_a_focus_is_throttled() {
        let reported = Reported::default();
        assert!(reported.is_news(Presence::Background, None));
        assert!(!reported.is_news(Presence::Background, None));
        assert!(reported.is_news(Presence::Focused, None));
        assert!(!reported.is_news(Presence::Focused, None));
        let thread = ThreadId::from_u128(1);
        assert!(reported.is_news(Presence::Focused, Some(thread)));
        assert!(reported.is_news(Presence::Idle, Some(thread)));
    }
}
