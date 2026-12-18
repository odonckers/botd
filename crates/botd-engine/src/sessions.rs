//! How many sessions each provider instance runs, held to its cap.
//!
//! A runner takes a [`Slot`] before it opens a session and keeps it in the
//! session until the session is dropped, so every way a session ends (a
//! close, the idle timeout, a provider that died, shutdown, a runner that
//! stopped) gives the slot back. An instance at its cap that a runner needs
//! a slot of asks its longest-idle session to close, and the runner waits
//! until a slot is free. A session asked to close takes no further turn.

use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use botd_domain::ProviderInstanceId;
use tokio::sync::Notify;
use tokio::time::Instant;

/// An instance's running sessions and its cap, as the engine reports them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionCount {
    pub running: usize,
    /// Absent for an instance the engine was given no cap for.
    pub max: Option<NonZeroUsize>,
}

pub(crate) struct Sessions {
    caps: BTreeMap<ProviderInstanceId, NonZeroUsize>,
    pools: Mutex<HashMap<ProviderInstanceId, Pool>>,
    /// Wakes the runners waiting for a slot: a slot was given back, or a
    /// session went idle and can be asked to close.
    changed: Notify,
}

#[derive(Default)]
struct Pool {
    next: u64,
    slots: HashMap<u64, Entry>,
}

struct Entry {
    /// Since when no turn runs on the session; `None` while one does.
    idle_since: Option<Instant>,
    /// The session was asked to close. It takes no further turn.
    closing: bool,
    close: Arc<Notify>,
}

impl Sessions {
    pub(crate) fn new(caps: BTreeMap<ProviderInstanceId, NonZeroUsize>) -> Self {
        Self {
            caps,
            pools: Mutex::new(HashMap::new()),
            changed: Notify::new(),
        }
    }

    fn pools(&self) -> MutexGuard<'_, HashMap<ProviderInstanceId, Pool>> {
        // Nothing panics while holding the lock.
        self.pools.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn count(&self, instance: &ProviderInstanceId) -> SessionCount {
        SessionCount {
            running: self.pools().get(instance).map_or(0, |p| p.slots.len()),
            max: self.caps.get(instance).copied(),
        }
    }

    /// A slot for a new session of `instance`, its turn running. At the
    /// cap, asks the longest-idle session to close and waits until a slot
    /// is free. Dropping the future gives up the wait.
    pub(crate) async fn acquire(self: &Arc<Self>, instance: &ProviderInstanceId) -> Slot {
        let mut waited = false;
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut pools = self.pools();
                let pool = pools.entry(instance.clone()).or_default();
                let cap = self.caps.get(instance).map(|c| c.get());
                if cap.is_none_or(|cap| pool.slots.len() < cap) {
                    return self.insert(instance, pool);
                }
                pool.ask_one_to_close();
            }
            if !waited {
                waited = true;
                tracing::info!(instance = %instance.0, "waiting for a session");
            }
            changed.await;
        }
    }

    fn insert(self: &Arc<Self>, instance: &ProviderInstanceId, pool: &mut Pool) -> Slot {
        let id = pool.next;
        pool.next += 1;
        let close = Arc::new(Notify::new());
        pool.slots.insert(
            id,
            Entry {
                idle_since: None,
                closing: false,
                close: Arc::clone(&close),
            },
        );
        Slot {
            sessions: Arc::clone(self),
            instance: instance.clone(),
            id,
            close,
        }
    }

    fn with_entry<T>(&self, slot: &Slot, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        self.pools()
            .get_mut(&slot.instance)
            .and_then(|pool| pool.slots.get_mut(&slot.id))
            .map(f)
    }
}

impl Pool {
    /// Asks the longest-idle session to close, unless the sessions already
    /// asked will free enough slots for the waiters.
    fn ask_one_to_close(&mut self) {
        if self.slots.values().any(|e| e.closing) {
            return;
        }
        let idlest = self
            .slots
            .values_mut()
            .filter_map(|e| e.idle_since.map(|since| (since, e)))
            .min_by_key(|(since, _)| *since);
        if let Some((_, entry)) = idlest {
            entry.closing = true;
            entry.close.notify_one();
        }
    }
}

/// A session's place under its instance's cap, given back when dropped.
pub(crate) struct Slot {
    sessions: Arc<Sessions>,
    instance: ProviderInstanceId,
    id: u64,
    close: Arc<Notify>,
}

impl Slot {
    /// Marks a turn running on the session. False when the session was
    /// asked to close: it must close instead.
    pub(crate) fn claim(&self) -> bool {
        self.sessions
            .with_entry(self, |e| {
                if e.closing {
                    return false;
                }
                e.idle_since = None;
                true
            })
            .unwrap_or(false)
    }

    /// Marks no turn running on the session since `since`.
    pub(crate) fn idle(&self, since: Instant) {
        self.sessions
            .with_entry(self, |e| e.idle_since = Some(since));
        self.sessions.changed.notify_waiters();
    }

    /// Resolves once the session is asked to close.
    pub(crate) fn asked_to_close(&self) -> impl Future<Output = ()> + Send + use<> {
        let close = Arc::clone(&self.close);
        async move { close.notified().await }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(pool) = self.sessions.pools().get_mut(&self.instance) {
            pool.slots.remove(&self.id);
        }
        self.sessions.changed.notify_waiters();
    }
}
