//! Recording steps without ever waiting for the database.
//!
//! [`Recorder::record`] puts a step in a bounded queue and returns. One
//! writer thread, with a connection of its own, takes the queue in batches
//! and inserts each batch in one statement, in a transaction that holds the
//! write lock like any other writer's. The order rows commit in is then the
//! order of their `written_at`, which `bot log -f` follows, and a prune never
//! meets a body file whose row is not yet written. A step has its id from the
//! moment it is described and the insert skips an id it has, so a batch tried
//! again after a failure whose outcome is unknown leaves one row per step.
//!
//! When the queue is full the oldest queued step is dropped to make room, and
//! the next batch starts with a `log.dropped` step that says how many went and
//! why. The batch the writer holds is not in the queue: it is being written,
//! and the writer tries it until it is.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use botd_domain::ThreadId;
use postgres::Client;

use crate::activity::{NewStep, PreparedStep, StepSink, insert};
use crate::connection::{self, Durability, begin_write};
use crate::error::StoreError;
use crate::redact::Redactor;
use crate::target::Target;

/// How large the queue may grow before the oldest step goes.
///
/// 4096 steps is far more than a turn makes in the seconds a writer can be
/// away (a busy turn makes tens a second), so only a database that stays
/// away drops anything. The byte bound keeps a flood of large bodies, a tool
/// that prints a file, from holding the memory of the server: 64 MiB is
/// small next to what a provider process itself uses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RecorderSettings {
    pub max_steps: usize,
    pub max_bytes: usize,
    /// The most steps one insert takes.
    pub batch: usize,
}

impl Default for RecorderSettings {
    fn default() -> Self {
        Self {
            max_steps: 4096,
            max_bytes: 64 * 1024 * 1024,
            batch: 256,
        }
    }
}

/// What the recorder has done, for a test or a status line.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct RecorderStats {
    /// Steps waiting for the writer.
    pub queued: usize,
    /// Steps the writer holds and has not yet written.
    pub in_flight: usize,
    /// Rows the writer inserted.
    pub written: u64,
    /// Steps dropped, whatever the reason.
    pub dropped: u64,
}

/// Records steps. Cloning shares the queue and the writer.
#[derive(Clone)]
pub struct Recorder {
    inner: Arc<Inner>,
}

/// Names the bot a thread belongs to, if it belongs to one.
pub type BotOfThread = Arc<dyn Fn(ThreadId) -> Option<String> + Send + Sync>;

struct Inner {
    shared: Arc<Shared>,
    redactor: Redactor,
    sink: StepSink,
    bot_of: OnceLock<BotOfThread>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The writer writes what is queued, then ends.
        self.shared.lock().closed = true;
        self.shared.wake.notify_all();
    }
}

struct Shared {
    state: Mutex<State>,
    /// The writer waits here for work.
    wake: Condvar,
    /// A flush waits here for the writer to catch up.
    caught_up: Condvar,
    settings: RecorderSettings,
}

#[derive(Default)]
struct State {
    queue: VecDeque<PreparedStep>,
    bytes: usize,
    in_flight: usize,
    closed: bool,
    dropped: Vec<Dropped>,
    written: u64,
    dropped_total: u64,
}

/// Steps lost for one reason since the writer last said so.
struct Dropped {
    reason: String,
    count: u64,
    first: SystemTime,
    last: SystemTime,
}

impl State {
    fn note_dropped(&mut self, reason: &str, at: SystemTime) {
        self.dropped_total += 1;
        match self.dropped.iter_mut().find(|d| d.reason == reason) {
            Some(d) => {
                d.count += 1;
                d.first = d.first.min(at);
                d.last = d.last.max(at);
            }
            None => self.dropped.push(Dropped {
                reason: reason.to_owned(),
                count: 1,
                first: at,
                last: at,
            }),
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Nothing panics while it holds the lock, and the state stays whole
        // if something did.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, step: PreparedStep) {
        let mut state = self.lock();
        if state.closed {
            return;
        }
        state.bytes += step.weight();
        state.queue.push_back(step);
        while state.queue.len() > 1
            && (state.queue.len() > self.settings.max_steps
                || state.bytes > self.settings.max_bytes)
        {
            if let Some(oldest) = state.queue.pop_front() {
                state.bytes -= oldest.weight();
                state.note_dropped("the queue was full", oldest.at());
            }
        }
        drop(state);
        self.wake.notify_one();
    }

    /// The next batch, waiting for one. `None` once the recorder is closed
    /// and has nothing left.
    fn take(&self) -> Option<Vec<PreparedStep>> {
        let mut state = self.lock();
        while state.queue.is_empty() && state.dropped.is_empty() {
            if state.closed {
                return None;
            }
            state = self
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let n = state.queue.len().min(self.settings.batch);
        let mut batch: Vec<PreparedStep> = state.queue.drain(..n).collect();
        for step in &batch {
            state.bytes -= step.weight();
        }
        let notes: Vec<_> = state
            .dropped
            .drain(..)
            .map(|d| PreparedStep::dropped(d.count, d.first, d.last, &d.reason))
            .collect();
        batch.splice(0..0, notes);
        state.in_flight = batch.len();
        Some(batch)
    }

    fn done(&self, inserted: u64) {
        let mut state = self.lock();
        state.in_flight = 0;
        state.written += inserted;
        let idle = state.queue.is_empty() && state.dropped.is_empty();
        drop(state);
        if idle {
            self.caught_up.notify_all();
        }
    }

    /// Waits between tries of a failing batch, and says whether the recorder
    /// is still open. A closed one waits briefly: it is only finishing.
    fn pause(&self, limit: Duration) -> bool {
        let open = !self.lock().closed;
        std::thread::sleep(if open {
            limit
        } else {
            limit.min(CLOSING_PAUSE)
        });
        open
    }
}

impl Recorder {
    /// Starts the writer, which connects when it first has something to
    /// write, and again whenever the connection breaks. The database must
    /// already hold the `steps` table: open a [`Store`](crate::Store) first.
    pub fn start(
        target: &Target,
        durability: Durability,
        sink: StepSink,
        redactor: Redactor,
        settings: RecorderSettings,
    ) -> Result<Self, StoreError> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            caught_up: Condvar::new(),
            settings,
        });
        let writer = Writer {
            shared: Arc::clone(&shared),
            target: target.clone(),
            durability,
            sink: sink.clone(),
            client: None,
        };
        std::thread::Builder::new()
            .name("botd-steps".to_owned())
            .spawn(move || writer.run())?;
        Ok(Self {
            inner: Arc::new(Inner {
                shared,
                redactor,
                sink,
                bot_of: OnceLock::new(),
            }),
        })
    }

    /// Makes every step on a thread carry the name of the bot the thread
    /// belongs to, and leaves such a step out of the plain sessions. It
    /// applies to steps prepared after it is set, once: a second call is
    /// ignored.
    pub fn set_bot_of_thread(&self, bot_of: BotOfThread) {
        let _ = self.inner.bot_of.set(bot_of);
    }

    /// Redacts and encodes a step, for [`Batch`](crate::Batch) to commit
    /// with a command.
    #[must_use]
    pub fn prepare(&self, step: NewStep) -> PreparedStep {
        let bot = match (self.inner.bot_of.get(), step.thread()) {
            (Some(bot_of), Some(thread)) if !step.has_bot() => bot_of(thread),
            _ => None,
        };
        match bot {
            Some(bot) => step.for_bot(bot),
            None => step,
        }
        .prepare(&self.inner.redactor)
    }

    /// Queues a step and returns at once. It reaches the database a moment
    /// later, or never if the database stays away until the queue overflows.
    pub fn record(&self, step: NewStep) {
        self.record_prepared(self.prepare(step));
    }

    /// Queues a step that was prepared earlier. A step whose id is already
    /// in the database is skipped when it is written.
    pub fn record_prepared(&self, step: PreparedStep) {
        self.inner.shared.push(step);
    }

    pub fn redactor(&self) -> &Redactor {
        &self.inner.redactor
    }

    pub fn sink(&self) -> &StepSink {
        &self.inner.sink
    }

    pub fn stats(&self) -> RecorderStats {
        let state = self.inner.shared.lock();
        RecorderStats {
            queued: state.queue.len(),
            in_flight: state.in_flight,
            written: state.written,
            dropped: state.dropped_total,
        }
    }

    /// Waits until everything queued so far is written, for at most `limit`.
    /// Returns whether it is.
    pub fn flush(&self, limit: Duration) -> bool {
        let shared = &self.inner.shared;
        let deadline = Instant::now() + limit;
        let mut state = shared.lock();
        while !(state.queue.is_empty() && state.in_flight == 0 && state.dropped.is_empty()) {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = shared
                .caught_up
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// How long the writer waits after a failed try, from the first to the cap.
const FIRST_PAUSE: Duration = Duration::from_millis(50);
const LONGEST_PAUSE: Duration = Duration::from_secs(2);
/// How long a closing recorder waits between tries.
const CLOSING_PAUSE: Duration = Duration::from_millis(100);
/// How many times a closing recorder tries a batch before it gives it up.
const TRIES_WHEN_CLOSING: u32 = 3;

struct Writer {
    shared: Arc<Shared>,
    target: Target,
    durability: Durability,
    sink: StepSink,
    client: Option<Client>,
}

impl Writer {
    fn run(mut self) {
        while let Some(batch) = self.shared.take() {
            let inserted = self.write(&batch);
            self.shared.done(inserted);
        }
    }

    /// Writes the batch, trying again until it is written, and returns how
    /// many rows are new. A step the database refuses for what it holds is
    /// dropped, and counted for the next `log.dropped`.
    fn write(&mut self, batch: &[PreparedStep]) -> u64 {
        let mut pause = FIRST_PAUSE;
        let mut tries = 0_u32;
        loop {
            match self.try_insert(batch) {
                Ok(inserted) => return inserted,
                Err(e) if e.is_transient() => {
                    tries += 1;
                    if !self.shared.pause(pause) && tries >= TRIES_WHEN_CLOSING {
                        self.give_up(batch, &format!("the database stayed away: {e}"));
                        return 0;
                    }
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
                Err(e) => return self.write_one_by_one(batch, &e),
            }
        }
    }

    /// The database refused the batch for what it holds. Each step goes in
    /// alone, so one bad step does not cost the rest.
    fn write_one_by_one(&mut self, batch: &[PreparedStep], first: &StoreError) -> u64 {
        if let [only] = batch {
            self.give_up(std::slice::from_ref(only), &format!("refused: {first}"));
            return 0;
        }
        let mut inserted = 0;
        for step in batch {
            match self.try_insert(std::slice::from_ref(step)) {
                Ok(n) => inserted += n,
                Err(e) if e.is_transient() => inserted += self.write(std::slice::from_ref(step)),
                Err(e) => self.give_up(std::slice::from_ref(step), &format!("refused: {e}")),
            }
        }
        inserted
    }

    fn give_up(&self, steps: &[PreparedStep], reason: &str) {
        let mut state = self.shared.lock();
        for step in steps {
            state.note_dropped(reason, step.at());
        }
    }

    fn try_insert(&mut self, steps: &[PreparedStep]) -> Result<u64, StoreError> {
        let client = match &mut self.client {
            Some(client) if !client.is_closed() => client,
            slot => slot.insert(connection::open(&self.target, Some(self.durability))?),
        };
        let result = write(client, &self.sink, steps);
        if client.is_closed() {
            self.client = None;
        }
        result
    }
}

/// Inserts the batch in a transaction that holds the write lock, as every
/// writer's does.
///
/// Holding it makes the order the rows commit in the order of their
/// `written_at`, so a reader that follows the log by it misses no row. It
/// also makes the batch and a prune take turns, so the prune never removes a
/// body file in the moment between the file being written and its row.
fn write(client: &mut Client, sink: &StepSink, steps: &[PreparedStep]) -> Result<u64, StoreError> {
    let mut tx = begin_write(client)?;
    let inserted = insert(&mut tx, sink, steps)?;
    tx.commit()?;
    Ok(inserted)
}
