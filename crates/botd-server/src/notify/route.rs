//! Where a notification goes first: the front ends in use, then the front
//! ends registered as notifiers. Pure, so the rules can be tested with a
//! clock the test sets.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use botd_domain::{EventFilter, NotifiedEvent, ThreadId};
use botd_protocol::{Notification, Presence};

use crate::hub::ConnId;

/// What the server knows of one connection's front end.
pub(crate) struct Front<T> {
    pub(crate) presence: Presence,
    /// When the presence was last reported.
    pub(crate) since: Instant,
    /// The thread it shows.
    pub(crate) viewing: Option<ThreadId>,
    /// What it registered to take, if it registered.
    pub(crate) registered: Option<EventFilter>,
    /// How frames reach it.
    pub(crate) outbox: T,
}

impl<T> Front<T> {
    /// A front end that has reported nothing, which counts as idle.
    pub(crate) fn new(outbox: T) -> Self {
        Self {
            presence: Presence::Idle,
            since: Instant::now(),
            viewing: None,
            registered: None,
            outbox,
        }
    }

    /// A front end whose last report is `focused` and arrived within
    /// `idle_after` is in use. Anything else is not.
    fn in_use(&self, now: Instant, idle_after: Duration) -> bool {
        self.presence == Presence::Focused && now.duration_since(self.since) < idle_after
    }

    /// Whether the front end shows `thread`, so the person sees what is
    /// about it.
    fn shows(&self, thread: Option<ThreadId>) -> bool {
        thread.is_some() && self.viewing == thread
    }

    fn registered_for(&self, event: NotifiedEvent) -> bool {
        self.registered.as_ref().is_some_and(|f| f.takes(event))
    }
}

/// Which of the first two stops took the notification.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Routed {
    /// Front ends in use took it. The connections it was sent to.
    InUse(Vec<ConnId>),
    /// The only front ends in use show the notification's thread. Nothing
    /// was sent, and nothing is chased.
    Watched,
    /// Registered notifiers took it.
    Registered(Vec<ConnId>),
    /// Neither did. The configured notifiers are next.
    Unclaimed,
}

/// Offers `notification` to the front ends in use, else to the registered
/// ones. `offer` hands a connection the frame and says whether it took it.
pub(crate) fn route<T>(
    fronts: &BTreeMap<ConnId, Front<T>>,
    notification: &Notification,
    now: Instant,
    idle_after: Duration,
    mut offer: impl FnMut(ConnId, &T) -> bool,
) -> Routed {
    let (watching, others): (Vec<_>, Vec<_>) = fronts
        .iter()
        .filter(|(_, f)| f.in_use(now, idle_after))
        .partition(|(_, f)| f.shows(notification.thread));
    let told: Vec<ConnId> = others
        .iter()
        .filter_map(|(id, f)| offer(**id, &f.outbox).then_some(**id))
        .collect();
    if !told.is_empty() {
        return Routed::InUse(told);
    }
    if !watching.is_empty() {
        return Routed::Watched;
    }
    let told: Vec<ConnId> = fronts
        .iter()
        .filter(|(_, f)| f.registered_for(notification.event))
        .filter_map(|(id, f)| offer(*id, &f.outbox).then_some(*id))
        .collect();
    if told.is_empty() {
        Routed::Unclaimed
    } else {
        Routed::Registered(told)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use botd_domain::Timestamp;

    use super::*;

    const IDLE: Duration = Duration::from_secs(300);

    fn note(event: NotifiedEvent, thread: Option<u128>) -> Notification {
        Notification {
            event,
            at: Timestamp(0),
            title: "t".to_owned(),
            detail: None,
            bot: None,
            thread: thread.map(ThreadId::from_u128),
            task: None,
            ask: None,
        }
    }

    fn front(presence: Presence, since: Instant) -> Front<()> {
        Front {
            presence,
            since,
            ..Front::new(())
        }
    }

    fn run(
        fronts: &BTreeMap<ConnId, Front<()>>,
        n: &Notification,
        now: Instant,
        full: &[ConnId],
    ) -> Routed {
        route(fronts, n, now, IDLE, |id, ()| !full.contains(&id))
    }

    #[test]
    fn a_front_end_in_use_gets_it_and_the_registered_ones_do_not() {
        let t0 = Instant::now();
        let mut fronts = BTreeMap::new();
        fronts.insert(1, front(Presence::Focused, t0));
        let mut phone = front(Presence::Background, t0);
        phone.registered = Some(EventFilter::All);
        fronts.insert(2, phone);
        fronts.insert(3, front(Presence::Background, t0));
        let n = note(NotifiedEvent::Decision, None);
        assert_eq!(run(&fronts, &n, t0, &[]), Routed::InUse(vec![1]));
    }

    #[test]
    fn a_focused_front_end_with_no_input_is_idle_after_idle_after() {
        let t0 = Instant::now();
        let mut fronts = BTreeMap::new();
        fronts.insert(1, front(Presence::Focused, t0));
        let n = note(NotifiedEvent::Decision, None);
        let almost = t0 + Duration::from_secs(299);
        assert_eq!(run(&fronts, &n, almost, &[]), Routed::InUse(vec![1]));
        assert_eq!(run(&fronts, &n, t0 + IDLE, &[]), Routed::Unclaimed);
    }

    #[test]
    fn background_idle_and_unreported_front_ends_are_not_in_use() {
        let t0 = Instant::now();
        let mut fronts = BTreeMap::new();
        fronts.insert(1, front(Presence::Background, t0));
        fronts.insert(2, front(Presence::Idle, t0));
        let n = note(NotifiedEvent::TaskFailed, None);
        assert_eq!(run(&fronts, &n, t0, &[]), Routed::Unclaimed);
    }

    #[test]
    fn registered_notifiers_take_only_the_events_they_named() {
        let t0 = Instant::now();
        let mut fronts = BTreeMap::new();
        let mut a = front(Presence::Idle, t0);
        a.registered = Some(EventFilter::Only(BTreeSet::from([NotifiedEvent::Decision])));
        fronts.insert(1, a);
        let mut b = front(Presence::Background, t0);
        b.registered = Some(EventFilter::All);
        fronts.insert(2, b);
        let decision = note(NotifiedEvent::Decision, None);
        let failed = note(NotifiedEvent::TaskFailed, None);
        assert_eq!(
            run(&fronts, &decision, t0, &[]),
            Routed::Registered(vec![1, 2])
        );
        assert_eq!(run(&fronts, &failed, t0, &[]), Routed::Registered(vec![2]));
    }

    #[test]
    fn a_front_end_showing_the_thread_is_not_told_and_the_person_is_not_chased() {
        let t0 = Instant::now();
        let mut fronts = BTreeMap::new();
        let mut watching = front(Presence::Focused, t0);
        watching.viewing = Some(ThreadId::from_u128(9));
        fronts.insert(1, watching);
        let mut phone = front(Presence::Idle, t0);
        phone.registered = Some(EventFilter::All);
        fronts.insert(2, phone);
        let here = note(NotifiedEvent::Decision, Some(9));
        assert_eq!(run(&fronts, &here, t0, &[]), Routed::Watched);
        let elsewhere = note(NotifiedEvent::Decision, Some(8));
        assert_eq!(run(&fronts, &elsewhere, t0, &[]), Routed::InUse(vec![1]));
    }

    #[test]
    fn a_full_queue_does_not_take_it_and_the_next_stop_does() {
        let t0 = Instant::now();
        let mut fronts = BTreeMap::new();
        fronts.insert(1, front(Presence::Focused, t0));
        let mut phone = front(Presence::Idle, t0);
        phone.registered = Some(EventFilter::All);
        fronts.insert(2, phone);
        let n = note(NotifiedEvent::Decision, None);
        assert_eq!(run(&fronts, &n, t0, &[1]), Routed::Registered(vec![2]));
        assert_eq!(run(&fronts, &n, t0, &[1, 2]), Routed::Unclaimed);
    }
}
