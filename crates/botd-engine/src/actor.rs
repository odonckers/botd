//! The thread actor: the one writer of a thread's stream.
//!
//! Client commands, settle results and the runner's reports for a thread
//! arrive on the actor's two mailboxes, and the actor handles them one at a
//! time. Each becomes one batch, decided by the domain against the actor's
//! copy of the stream state and committed through the store thread. The
//! copy is the state the log folds to: the actor holds nothing the log
//! cannot rebuild. What the provider session is doing is the runner's to
//! know ([`crate::runner`]).
//!
//! The control mailbox (client commands, settle results, shutdown) is read
//! before the runner's reports (provider events, effect results, a
//! session's end), so a command never waits behind a provider's backlog.
//! The report mailbox is bounded, which is what slows a provider that
//! outruns the store.
//!
//! An actor starts by doing for its thread what boot does. Sessions live in
//! the actor's runner, so a turn in flight has lost its session and is
//! recovered; then the thread's pending effects are picked up. An actor
//! that cannot go on closes its session and steps aside, and a new one
//! starts after a pause and recovers the thread the same way. When the
//! store refuses a batch the engine decided, the actor's state or logic is
//! wrong; a refusal that comes back after that restart will come back
//! after every restart, so the thread stops instead: it is reported, and
//! answers every command with [`EngineError::ThreadStopped`] until the
//! server restarts.

mod commit;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    BotEngineCommand, BotId, BotStream, Capability, CommandId, EngineCommand, Feature, InboxId,
    InboxSource, InboxState, ItemContent, MemoryRefusal, ProviderInstanceId, Rejection,
    RequestResolution, StepKind, TaskId, TaskPhase, ThreadCommand, ThreadId, ThreadRole,
    ThreadStream, TurnCheckpoint, TurnId, TurnOutcome, TurnPhase,
};
use botd_provider::{ProviderDriver, ProviderEvent, TurnInput};
use botd_store::{CommitError, NewStep, Outcome};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use self::commit::{Id, decide_all};
use crate::bots::{self, REMEMBER_RETRY, RememberJob};
use crate::effects::{self, Effect, Kind, Subject};
use crate::runner::{Answered, Done, Interrupt, Job, Report, Runner, RunnerHandle};
use crate::steps::Whose;
use crate::store::CommitFailure;
use crate::{EngineError, Shared, now, stream};

/// How many reports wait for the actor before the runner waits for room.
const REPORT_MAILBOX: usize = 256;

/// The first pause before a stopped actor starts again. It doubles with
/// each stop that follows soon after, up to [`RESTART_MAX`].
const RESTART_PAUSE: Duration = Duration::from_millis(100);
const RESTART_MAX: Duration = Duration::from_secs(10);
/// An actor that ran this long before it stopped restarts at the first
/// pause, and a refusal before it does not count against it.
const RESTART_RESET: Duration = Duration::from_secs(60);

/// What reaches an actor on its control mailbox.
pub(crate) enum Msg {
    Client {
        id: CommandId,
        command: ThreadCommand,
        reply: oneshot::Sender<Result<Outcome, EngineError>>,
    },
    /// A fact the engine records on the thread on behalf of a caller that is
    /// not the thread's own: a message from another thread of the bot.
    Engine {
        id: CommandId,
        command: EngineCommand,
        reply: oneshot::Sender<Result<Outcome, EngineError>>,
    },
    /// Another stream owes this thread something, as a bot's does the
    /// thread it opens or replaces. Carry out what the thread's pending
    /// effects say, and answer once that is done.
    Resume {
        done: oneshot::Sender<Result<(), EngineError>>,
    },
    Settled {
        effect: Effect,
        checkpoint: TurnCheckpoint,
    },
    /// What the memory server did with a turn.
    Remembered {
        effect: Effect,
        outcome: Remembered,
    },
    Shutdown {
        done: oneshot::Sender<()>,
    },
}

/// How a call to the memory server for a turn ended.
pub(crate) enum Remembered {
    Stored,
    /// The server refused the turn in a way sending it again cannot mend.
    /// The turn is given up on, with the reason.
    Dropped(String),
    /// The server could not be reached or failed. The effect stays pending
    /// and is tried again.
    Retry,
}

impl Remembered {
    /// What the memory server's answer to a `remember` means for the turn.
    ///
    /// A refusal of the request, or a server that does not offer the call,
    /// answers the same way every time, so the turn is given up on. A server
    /// that cannot be reached, fails, or refuses for want of a credential a
    /// person can still add, gets another try.
    pub(crate) fn of<T>(answer: &Result<T, botd_memory::Error>) -> Self {
        match answer {
            Ok(_) => Self::Stored,
            Err(botd_memory::Error::Unsupported { call }) => {
                Self::Dropped(format!("the memory server does not offer `{call}`"))
            }
            Err(botd_memory::Error::Refused { code, message })
                if !matches!(code, MemoryRefusal::Unauthorized | MemoryRefusal::Forbidden) =>
            {
                Self::Dropped(message.clone())
            }
            Err(_) => Self::Retry,
        }
    }
}

impl Msg {
    /// Answers a message no actor will handle: a client hears to retry.
    pub(crate) fn refuse(self) {
        match self {
            Self::Client { reply, .. } | Self::Engine { reply, .. } => {
                let _ = reply.send(Err(EngineError::Unavailable));
            }
            Self::Resume { done } => {
                let _ = done.send(Err(EngineError::Unavailable));
            }
            Self::Shutdown { done } => {
                let _ = done.send(());
            }
            // The store still holds the effect pending; the next actor
            // picks it up.
            Self::Settled { .. } | Self::Remembered { .. } => {}
        }
    }
}

/// What an actor did when it started.
pub(crate) struct Started {
    /// It settled a turn left in flight.
    pub(crate) recovered: bool,
    /// The thread's pending effects it picked up.
    pub(crate) effects: usize,
}

/// The stops that came before an actor, without a long run between them.
#[derive(Clone, Copy, Default)]
pub(crate) struct Restarts {
    attempt: u32,
    /// The last stop was the store refusing a batch.
    refused: bool,
}

/// Why the actor cannot go on.
#[derive(Debug)]
enum Fatal {
    /// The store failed past its retries, or stopped. The next actor may
    /// find it working.
    Storage,
    /// The store refused a batch the engine decided and wrote nothing: the
    /// actor's state or its logic is wrong.
    Refused(String),
}

impl From<CommitFailure> for Fatal {
    fn from(failure: CommitFailure) -> Self {
        match failure {
            CommitFailure::Storage => Self::Storage,
            CommitFailure::Refused(e) => Self::Refused(e.to_string()),
        }
    }
}

struct Actor {
    id: ThreadId,
    state: ThreadStream,
    shared: Arc<Shared>,
    /// The actor's own control mailbox, for settle tasks to report on.
    me: mpsc::UnboundedSender<Msg>,
    runner: RunnerHandle,
    /// Effects to start once the current message is handled.
    todo: VecDeque<Effect>,
    /// Effects handed out and not yet recorded done.
    running: BTreeSet<CommandId>,
    /// Checkpoint captures in progress, aborted when the actor stops.
    settling: Vec<AbortHandle>,
    /// How soon the inbox item that failed to be delivered is tried again.
    redelivery: Redelivery,
}

/// Holds back the next try of an inbox item whose turn ended before the
/// provider took its prompt, so a provider that keeps failing is not asked
/// again at once, without end. It lives only as long as the actor: a new
/// actor tries the item again straight away.
#[derive(Default)]
struct Redelivery {
    /// No try of an item that was tried before may start earlier.
    not_before: Option<tokio::time::Instant>,
    /// The instant a wake is set for.
    waking: Option<tokio::time::Instant>,
}

/// The wait before an inbox item is tried a second time. It doubles for each
/// try after, up to [`REDELIVERY_LIMIT`].
const REDELIVERY: Duration = Duration::from_secs(2);
const REDELIVERY_LIMIT: Duration = Duration::from_secs(60);

/// Why the actor's loop ended.
enum Stop {
    Shutdown(oneshot::Sender<()>),
    Fatal(Fatal),
}

pub(crate) type Ready = oneshot::Sender<Result<Started, EngineError>>;

/// Starts an actor for `id` and returns its control mailbox. `ready` hears
/// once it has recovered the thread, or why it could not.
pub(crate) fn spawn(
    shared: Arc<Shared>,
    id: ThreadId,
    ready: Option<Ready>,
    restarts: Restarts,
) -> mpsc::UnboundedSender<Msg> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(run(shared, id, tx.clone(), rx, ready, restarts));
    tx
}

async fn run(
    shared: Arc<Shared>,
    id: ThreadId,
    me: mpsc::UnboundedSender<Msg>,
    mut control: mpsc::UnboundedReceiver<Msg>,
    mut ready: Option<Ready>,
    restarts: Restarts,
) {
    let began = Instant::now();
    let loaded = shared
        .store
        .run(move |s| s.read(|r| r.load::<ThreadStream>(id)))
        .await;
    let why = match loaded {
        Ok(Ok(state)) => {
            let (reports_tx, mut reports) = mpsc::channel(REPORT_MAILBOX);
            let runner = Runner::spawn(id, Arc::clone(&shared), reports_tx);
            let mut actor = Actor {
                id,
                state,
                shared: Arc::clone(&shared),
                me: me.clone(),
                runner,
                todo: VecDeque::new(),
                running: BTreeSet::new(),
                settling: Vec::new(),
                redelivery: Redelivery::default(),
            };
            let outcome = match actor.start_up().await {
                Ok(started) => {
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(Ok(started));
                    }
                    actor.serve(&mut control, &mut reports).await
                }
                Err(fatal) => Stop::Fatal(fatal),
            };
            actor.wind_down(&mut reports).await;
            match outcome {
                Stop::Shutdown(done) => {
                    let _ = done.send(());
                    return;
                }
                Stop::Fatal(fatal) => fatal,
            }
        }
        Ok(Err(e)) => {
            tracing::warn!(thread = %id, error = %e, "the thread actor could not load its stream");
            Fatal::Storage
        }
        Err(_) => Fatal::Storage,
    };
    stop(&shared, id, &me, control, ready, restarts, began, why).await;
}

/// Steps a stopped actor aside. A refusal that follows a refusal stops the
/// thread; anything else answers what waits in the mailbox and starts a
/// new actor after a pause, unless the engine is stopping.
#[expect(clippy::too_many_arguments, reason = "the parts of a stopped actor")]
async fn stop(
    shared: &Arc<Shared>,
    id: ThreadId,
    me: &mpsc::UnboundedSender<Msg>,
    mut control: mpsc::UnboundedReceiver<Msg>,
    ready: Option<Ready>,
    restarts: Restarts,
    began: Instant,
    why: Fatal,
) {
    let before = if began.elapsed() > RESTART_RESET {
        Restarts::default()
    } else {
        restarts
    };
    let restarting = !shared.stopping();
    if let Fatal::Refused(reason) = &why
        && before.refused
        && restarting
    {
        tracing::error!(
            thread = %id,
            %reason,
            "the store refused the thread's batch again after a restart; the thread is stopped until the server restarts"
        );
        if let Some(ready) = ready {
            let _ = ready.send(Err(EngineError::ThreadStopped(reason.clone())));
        }
        stopped(&mut control, reason).await;
        return;
    }
    let error = match &why {
        Fatal::Storage => {
            tracing::error!(thread = %id, "the thread actor stopped on a store failure; its session is closed");
            EngineError::Unavailable
        }
        Fatal::Refused(reason) => {
            tracing::error!(thread = %id, %reason, "the store refused a batch the engine decided; the thread actor restarts");
            EngineError::Refused(reason.clone())
        }
    };
    if let Some(ready) = ready {
        let _ = ready.send(Err(error));
    }
    shared.retire(id, me, &mut control, restarting);
    while let Ok(msg) = control.try_recv() {
        msg.refuse();
    }
    if !restarting {
        return;
    }
    let next = Restarts {
        attempt: before.attempt.saturating_add(1),
        refused: matches!(why, Fatal::Refused(_)),
    };
    let pause = RESTART_PAUSE
        .saturating_mul(1 << next.attempt.min(8))
        .min(RESTART_MAX);
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        tokio::time::sleep(pause).await;
        shared.start_actor(id, None, next);
    });
}

/// A stopped thread: it holds no session and runs nothing, and it answers
/// every command with why it stopped until shutdown. The log is untouched,
/// so the next server, with the engine fixed, recovers the thread.
async fn stopped(control: &mut mpsc::UnboundedReceiver<Msg>, reason: &str) {
    while let Some(msg) = control.recv().await {
        match msg {
            Msg::Client { reply, .. } | Msg::Engine { reply, .. } => {
                let _ = reply.send(Err(EngineError::ThreadStopped(reason.to_owned())));
            }
            Msg::Resume { done } => {
                let _ = done.send(Err(EngineError::ThreadStopped(reason.to_owned())));
            }
            Msg::Shutdown { done } => {
                let _ = done.send(());
                return;
            }
            Msg::Settled { .. } | Msg::Remembered { .. } => {}
        }
    }
}

impl Actor {
    /// Does for the thread what boot does: settles a turn left in flight,
    /// then picks up the thread's pending effects.
    async fn start_up(&mut self) -> Result<Started, Fatal> {
        let recovered = self.recover().await?;
        let effects = self.resume_pending().await?;
        self.drain().await?;
        Ok(Started { recovered, effects })
    }

    async fn serve(
        &mut self,
        control: &mut mpsc::UnboundedReceiver<Msg>,
        reports: &mut mpsc::Receiver<Report>,
    ) -> Stop {
        loop {
            let step = tokio::select! {
                biased;
                msg = control.recv() => match msg {
                    Some(Msg::Shutdown { done }) => return Stop::Shutdown(done),
                    Some(msg) => self.handle(msg).await,
                    // The actor holds a sender itself, so this never happens.
                    None => return Stop::Fatal(Fatal::Storage),
                },
                Some(report) = reports.recv() => self.on_report(report).await,
            };
            if let Err(fatal) = step {
                return Stop::Fatal(fatal);
            }
            if let Err(fatal) = self.drain().await {
                return Stop::Fatal(fatal);
            }
        }
    }

    /// Stops everything the actor started: checkpoint captures, the report
    /// mailbox (so the runner never waits on an actor that is gone), and
    /// the runner, which closes the session within the call deadline.
    /// Reports left in the mailbox are dropped unread: a binding among them
    /// holds the acknowledgement the runner waits on.
    async fn wind_down(self, reports: &mut mpsc::Receiver<Report>) {
        for task in &self.settling {
            task.abort();
        }
        reports.close();
        while reports.try_recv().is_ok() {}
        self.runner.stop().await;
    }

    async fn handle(&mut self, msg: Msg) -> Result<(), Fatal> {
        match msg {
            Msg::Client { id, command, reply } => {
                let shared = Arc::clone(&self.shared);
                let result = self
                    .commit(Id::Client(id, &command), |s| {
                        let events = s.decide(&command)?;
                        allowed(s, &command, &shared)?;
                        Ok(events)
                    })
                    .await;
                match result {
                    Ok(outcome) => {
                        let _ = reply.send(Ok(outcome));
                    }
                    // The client's mistake, refused before anything was
                    // written: the actor's state is still the log's.
                    Err(CommitFailure::Refused(CommitError::CommandIdTaken { stream, .. })) => {
                        let _ = reply.send(Err(EngineError::CommandIdTaken { stream }));
                    }
                    // The command owes an effect under the client's own id:
                    // only an id in the engine's space does that.
                    Err(CommitFailure::Refused(CommitError::EffectIdTaken(taken)))
                        if taken == id =>
                    {
                        let _ = reply.send(Err(EngineError::ReservedCommandId(id)));
                    }
                    Err(failure) => {
                        let fatal = Fatal::from(failure);
                        let _ = reply.send(Err(match &fatal {
                            Fatal::Storage => EngineError::Unavailable,
                            Fatal::Refused(reason) => EngineError::Refused(reason.clone()),
                        }));
                        return Err(fatal);
                    }
                }
            }
            Msg::Engine { id, command, reply } => {
                match self
                    .commit(Id::Fresh(id), |s| s.decide_engine(&command))
                    .await
                {
                    Ok(outcome) => {
                        let _ = reply.send(Ok(outcome));
                    }
                    Err(failure) => {
                        let fatal = Fatal::from(failure);
                        let _ = reply.send(Err(match &fatal {
                            Fatal::Storage => EngineError::Unavailable,
                            Fatal::Refused(reason) => EngineError::Refused(reason.clone()),
                        }));
                        return Err(fatal);
                    }
                }
            }
            Msg::Resume { done } => {
                self.resume_pending().await?;
                self.drain().await?;
                let _ = done.send(Ok(()));
            }
            Msg::Remembered { effect, outcome } => {
                self.running.remove(&effect.id);
                match outcome {
                    Remembered::Stored => self.record_done(effect, &[]).await?,
                    Remembered::Dropped(why) => {
                        self.record_dropped(effect, &why);
                        self.record_done(effect, &[]).await?;
                    }
                    Remembered::Retry => self.todo.push_back(effect),
                }
            }
            Msg::Settled { effect, checkpoint } => {
                let Subject::Turn(turn) = effect.subject else {
                    return Ok(());
                };
                self.running.remove(&effect.id);
                let command = EngineCommand::SettleTurn { turn, checkpoint };
                self.record_done(effect, &[command]).await?;
            }
            Msg::Shutdown { .. } => {}
        }
        Ok(())
    }

    /// Whose steps this thread's are.
    fn whose(&self) -> Whose {
        Whose::new(self.id, self.role())
    }

    fn role(&self) -> ThreadRole {
        self.state
            .thread()
            .map_or(ThreadRole::Session, botd_domain::Thread::role)
    }

    /// Records that a turn will not be remembered, and why.
    fn record_dropped(&self, effect: Effect, why: &str) {
        tracing::warn!(thread = %self.id, %why, "a turn was not remembered; the memory server refused it");
        let mut step = NewStep::point(
            StepKind::BotRememberDropped,
            format!("not remembered: {why}"),
        );
        if let Subject::Turn(turn) = effect.subject {
            step = step.in_turn(turn);
        }
        self.shared.steps.record(self.whose().attach(step));
    }

    async fn on_report(&mut self, report: Report) -> Result<(), Fatal> {
        match report {
            Report::Bound {
                provider,
                native,
                recorded,
            } => {
                self.record(&EngineCommand::BindNativeThread { provider, native })
                    .await?;
                let _ = recorded.send(());
            }
            Report::Primed {
                turn,
                priming,
                recorded,
            } => {
                self.record(&EngineCommand::RecordPriming { turn, priming })
                    .await?;
                let _ = recorded.send(());
            }
            Report::Event(event) => self.ingest(event).await?,
            Report::Done { effect, done } => {
                self.running.remove(&effect.id);
                let commands: Vec<EngineCommand> =
                    self.ended_by(effect, done).into_iter().collect();
                self.record_done(effect, &commands).await?;
            }
            Report::Ended { left_open } => {
                if let Some(turn) = left_open {
                    self.session_ended(turn).await?;
                }
            }
        }
        Ok(())
    }

    /// Settles the turn in flight, if there is one. Its session is gone:
    /// sessions live in this actor's runner, which is new.
    async fn recover(&mut self) -> Result<bool, Fatal> {
        let Some(turn) = self
            .state
            .thread()
            .and_then(|t| t.in_flight_turn())
            .map(botd_domain::Turn::id)
        else {
            return Ok(false);
        };
        let id = Id::Derived(effects::derived("recover", self.id, turn.as_uuid()));
        let command = EngineCommand::RecoverTurn { turn };
        if let Outcome::Rejected(rejection) = self.commit(id, |s| s.decide_engine(&command)).await?
        {
            tracing::error!(thread = %self.id, turn = %turn, %rejection, "recovery was refused");
        }
        Ok(true)
    }

    /// Starts owed effects, then the next queued turn if the thread is idle.
    async fn drain(&mut self) -> Result<(), Fatal> {
        loop {
            if let Some(effect) = self.todo.pop_front() {
                self.start(effect).await?;
                continue;
            }
            let Some(thread) = self.state.thread() else {
                return Ok(());
            };
            if thread.in_flight_turn().is_some() {
                return Ok(());
            }
            let Some(next) = thread.next_queued_turn().map(botd_domain::Turn::id) else {
                if self.deliver_inbox().await? {
                    continue;
                }
                return Ok(());
            };
            let id = Id::Derived(effects::derived("start", self.id, next.as_uuid()));
            let command = EngineCommand::StartTurn { turn: next };
            if let Outcome::Rejected(rejection) =
                self.commit(id, |s| s.decide_engine(&command)).await?
            {
                tracing::error!(thread = %self.id, turn = %next, %rejection, "the next turn was refused");
                return Ok(());
            }
        }
    }

    /// Queues the turn that delivers the oldest inbox item nothing has
    /// delivered, when the thread has nothing else to do. Says whether it
    /// queued one.
    async fn deliver_inbox(&mut self) -> Result<bool, Fatal> {
        let Some(thread) = self.state.thread() else {
            return Ok(false);
        };
        // A thread that was replaced takes no more work.
        if thread.is_archived() {
            return Ok(false);
        }
        let Some(entry) = thread
            .next_inbox()
            .filter(|e| thread.inbox_state(e) == InboxState::Pending)
        else {
            return Ok(false);
        };
        let item = entry.id();
        let tried = entry.attempts();
        if tried > 0 {
            let now = tokio::time::Instant::now();
            if let Some(at) = self.redelivery.not_before.filter(|at| *at > now) {
                self.wake_at(at);
                return Ok(false);
            }
        }
        let (id, turn, prompt) = effects::delivery(self.id, item, tried);
        let command = EngineCommand::DeliverInbox { item, turn, prompt };
        match self
            .commit(Id::Derived(id), |s| s.decide_engine(&command))
            .await?
        {
            Outcome::Accepted { events } => {
                let wait = REDELIVERY
                    .saturating_mul(2u32.saturating_pow(tried))
                    .min(REDELIVERY_LIMIT);
                self.redelivery.not_before = Some(tokio::time::Instant::now() + wait);
                Ok(events.start != events.end)
            }
            Outcome::Rejected(rejection) => {
                tracing::error!(thread = %self.id, item = %item, %rejection, "an inbox item was refused");
                Ok(false)
            }
        }
    }

    /// Has the actor look at its inbox again at `at`, once.
    fn wake_at(&mut self, at: tokio::time::Instant) {
        if self.redelivery.waking == Some(at) {
            return;
        }
        self.redelivery.waking = Some(at);
        self.settling.retain(|task| !task.is_finished());
        let me = self.me.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep_until(at).await;
            let (done, _) = oneshot::channel();
            let _ = me.send(Msg::Resume { done });
        });
        self.settling.push(task.abort_handle());
    }

    /// Hands an effect out, or records it done when the stream shows it is
    /// no longer needed.
    async fn start(&mut self, effect: Effect) -> Result<(), Fatal> {
        if !self.running.insert(effect.id) {
            return Ok(());
        }
        let handed = match (effect.kind, effect.subject) {
            (Kind::Remember, Subject::Turn(turn)) => {
                self.remembering(turn).await?.map(Handout::Remember)
            }
            (Kind::OpenThread, Subject::Bot(bot)) => self.opening(bot).await?.map(Handout::Facts),
            (Kind::InboxQueue, Subject::Task(task)) => self
                .queueing(task)
                .await?
                .map(|command| Handout::Facts(vec![command])),
            (Kind::WorkerResult, Subject::Worker { thread, turn }) => self
                .resulting(effect, thread, turn)
                .await?
                .map(|command| Handout::Facts(vec![command])),
            (Kind::TaskTaken, Subject::Task(task)) => {
                self.running.remove(&effect.id);
                return self.task_taken(effect, task).await;
            }
            (Kind::WorkerStop, Subject::Task(_)) => {
                self.running.remove(&effect.id);
                return self.stopping(effect).await;
            }
            _ => handout(self.id, &self.state, &self.shared.drivers, effect),
        };
        let Some(handout) = handed else {
            self.running.remove(&effect.id);
            self.record_done(effect, &[]).await?;
            return Ok(());
        };
        if let Handout::Facts(commands) = handout {
            self.running.remove(&effect.id);
            return self.record_done(effect, &commands).await;
        }
        let at = now();
        let counted = self
            .shared
            .store
            .run(move |s| s.record_effect_attempt(effect.id, at, None))
            .await;
        match counted {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => tracing::warn!(
                thread = %self.id,
                effect = %effect.id,
                error = %e,
                "could not count an attempt at an effect"
            ),
            Err(_) => tracing::warn!(
                thread = %self.id,
                effect = %effect.id,
                "could not count an attempt at an effect: the store stopped"
            ),
        }
        match handout {
            Handout::Job(job) => self.runner.job(job),
            Handout::Interrupt(interrupt) => self.runner.interrupt(interrupt),
            Handout::Settle(turn) => self.settle(effect, turn),
            Handout::Remember(job) => self.remember(effect, job),
            Handout::Facts(_) => {}
        }
        Ok(())
    }

    /// What the bot's memory is to be told of `turn`, or `None` when there
    /// is nothing to tell: no memory server, or the turn has no reply.
    async fn remembering(&self, turn: TurnId) -> Result<Option<RememberJob>, Fatal> {
        let (Ok(_), Some(thread)) = (&self.shared.memory, self.state.thread()) else {
            return Ok(None);
        };
        let Some(bot) = thread.role().standing_bot() else {
            return Ok(None);
        };
        let name = self.bot_stream(bot).await?.bot().map(|b| b.name().clone());
        Ok(name.and_then(|name| bots::remember_job(thread, turn, name)))
    }

    /// The commands that create this thread as the bot's stream says it is
    /// made, or `None` when the bot's stream no longer says it exists.
    async fn opening(&self, bot: BotId) -> Result<Option<Vec<EngineCommand>>, Fatal> {
        let state = self.bot_stream(bot).await?;
        Ok(bots::creation(&state, self.id))
    }

    /// The command that puts a task in this thread's inbox, or `None` when
    /// the task was taken, ended, or belongs to another thread's inbox.
    async fn queueing(&self, task: TaskId) -> Result<Option<EngineCommand>, Fatal> {
        let Some(bot) = self.role().standing_bot() else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        let Some(bot) = state.bot() else {
            return Ok(None);
        };
        let ours = bot.standing().is_some_and(|s| s.thread == self.id);
        Ok(bot
            .task(task)
            .filter(|t| ours && t.phase() == TaskPhase::Queued)
            .map(|t| EngineCommand::QueueInbox {
                item: InboxId::from_uuid(task.as_uuid()),
                source: InboxSource::Task { task },
                text: bots::task_text(t),
            }))
    }

    /// The command that tells this thread what a worker's turn came to, or
    /// `None` when its task is no longer open: nobody is waiting for it.
    async fn resulting(
        &self,
        effect: Effect,
        worker: ThreadId,
        turn: TurnId,
    ) -> Result<Option<EngineCommand>, Fatal> {
        let Some(bot) = self.role().bot() else {
            return Ok(None);
        };
        let stream: ThreadStream = self
            .shared
            .store
            .run(move |s| s.read(|r| r.load(worker)))
            .await
            .map_err(|_| Fatal::Storage)?
            .map_err(|e| {
                tracing::warn!(thread = %self.id, error = %e, "could not read a worker's stream");
                Fatal::Storage
            })?;
        let Some(found) = stream.thread() else {
            return Ok(None);
        };
        let Some(task) = found.role().task() else {
            return Ok(None);
        };
        let state = self.bot_stream(bot).await?;
        let open = state
            .bot()
            .and_then(|b| b.task(task))
            .is_some_and(|t| t.phase().is_open());
        Ok(open.then(|| EngineCommand::QueueInbox {
            item: InboxId::from_uuid(effect.id.as_uuid()),
            source: InboxSource::WorkerResult {
                task,
                thread: worker,
            },
            text: bots::result_text(found, turn),
        }))
    }

    /// Records, on the bot's stream, that this thread took the task up. The
    /// effect's own command id is the bot's command, so the record and the
    /// end of the effect are one commit.
    async fn task_taken(&self, effect: Effect, task: TaskId) -> Result<(), Fatal> {
        let Some(bot) = self.role().standing_bot() else {
            return Ok(());
        };
        let outcome = stream::dispatch::<BotStream>(&self.shared, bot, effect.id, move |s| {
            let events = s.decide(&BotEngineCommand::StartTask { task })?;
            let owed = effects::bot_owed(s, &events);
            Ok((events, owed))
        })
        .await;
        match outcome {
            Ok(_) => Ok(()),
            Err(EngineError::Unavailable) => Err(Fatal::Storage),
            Err(error) => Err(Fatal::Refused(error.to_string())),
        }
    }

    /// Ends the thread's work for a task that ended: cancels the turns
    /// queued and interrupts the one in flight.
    async fn stopping(&mut self, effect: Effect) -> Result<(), Fatal> {
        self.commit(Id::Effect(effect.id), |s| Ok(work_stopped(s)))
            .await?;
        Ok(())
    }

    async fn bot_stream(&self, bot: BotId) -> Result<BotStream, Fatal> {
        self.shared
            .store
            .run(move |s| s.read(|r| r.load(bot)))
            .await
            .map_err(|_| Fatal::Storage)?
            .map_err(|e| {
                tracing::warn!(thread = %self.id, error = %e, "could not read a bot's stream");
                Fatal::Storage
            })
    }

    /// Records the turn in the bot's memory on a task of its own, so a slow
    /// memory server holds up neither the actor nor the runner. A failure
    /// waits a while and tries again: the effect stays pending until the
    /// memory server has the turn.
    fn remember(&mut self, effect: Effect, job: RememberJob) {
        self.settling.retain(|task| !task.is_finished());
        let Ok(memory) = self.shared.memory.clone() else {
            return;
        };
        let me = self.me.clone();
        let task = tokio::spawn(async move {
            let answer = memory.remember(&job.bot, &job.memory).await;
            let outcome = Remembered::of(&answer);
            if let (Remembered::Retry, Err(e)) = (&outcome, &answer) {
                tracing::warn!(bot = %job.bot, error = %e, "a turn was not remembered; trying again later");
                tokio::time::sleep(REMEMBER_RETRY).await;
            }
            let _ = me.send(Msg::Remembered { effect, outcome });
        });
        self.settling.push(task.abort_handle());
    }

    /// Captures the turn-end checkpoint on its own task, so a slow capture
    /// holds up neither the actor nor the runner, and shutdown can abort it.
    fn settle(&mut self, effect: Effect, turn: TurnId) {
        self.settling.retain(|task| !task.is_finished());
        let checkpoints = Arc::clone(&self.shared.checkpoints);
        let (thread, me) = (self.id, self.me.clone());
        let task = tokio::spawn(async move {
            let checkpoint = checkpoints.turn_end(thread, turn).await;
            let _ = me.send(Msg::Settled { effect, checkpoint });
        });
        self.settling.push(task.abort_handle());
    }

    /// The fact a runner's result records: the end of a turn the provider
    /// could not carry on with, or nothing.
    fn ended_by(&self, effect: Effect, done: Done) -> Option<EngineCommand> {
        let (turn, reason) = match (done, effect.subject) {
            (Done::Started(Err(reason)), Subject::Turn(turn)) => {
                tracing::warn!(thread = %self.id, turn = %turn, %reason, "the turn did not start");
                (turn, reason)
            }
            (Done::Answered(Answered::Refused(reason)), Subject::Request(request)) => {
                tracing::warn!(thread = %self.id, request = %request, %reason, "the provider did not take an answer");
                let turn = self.state.thread()?.request(request)?.turn();
                (
                    turn,
                    format!("the provider did not take the answer: {reason}"),
                )
            }
            _ => return None,
        };
        Some(self.turn_ended(turn, reason))
    }

    /// Records the facts that carry an effect out, as one batch under the
    /// effect's own id, which ends it. No facts ends an effect that is no
    /// longer needed.
    async fn record_done(
        &mut self,
        effect: Effect,
        commands: &[EngineCommand],
    ) -> Result<(), Fatal> {
        self.commit(Id::Effect(effect.id), |s| decide_all(s, commands))
            .await?;
        Ok(())
    }

    /// The engine ends a turn the provider could not carry on with:
    /// interrupted if the user asked for that, failed otherwise.
    fn turn_ended(&self, turn: TurnId, reason: String) -> EngineCommand {
        let interrupted = self
            .state
            .thread()
            .and_then(|t| t.turn(turn))
            .is_some_and(botd_domain::Turn::interrupt_requested);
        let outcome = if interrupted {
            TurnOutcome::Interrupted
        } else {
            TurnOutcome::Failed { message: reason }
        };
        EngineCommand::ReportTurnEnded { turn, outcome }
    }

    async fn ingest(&mut self, event: ProviderEvent) -> Result<(), Fatal> {
        if let Some(other) = event.thread().filter(|t| *t != self.id) {
            tracing::warn!(
                thread = %self.id,
                other = %other,
                ?event,
                "dropped an event for another thread"
            );
            return Ok(());
        }
        if let ProviderEvent::Delta(delta) = event {
            let _ = self.shared.deltas.send(delta);
            return Ok(());
        }
        let commands = event.engine_commands();
        if !commands.is_empty()
            && let Outcome::Rejected(rejection) = self
                .commit(Id::fresh(), |s| decide_all(s, &commands))
                .await?
        {
            tracing::warn!(thread = %self.id, %rejection, ?event, "refused a provider event");
        }
        Ok(())
    }

    /// The session `turn` ran on ended, and nothing reported the turn
    /// ended. It ends here, so it still settles.
    async fn session_ended(&mut self, turn: TurnId) -> Result<(), Fatal> {
        let open = self
            .state
            .thread()
            .and_then(|t| t.turn(turn))
            .is_some_and(|t| t.phase().is_in_flight() && t.phase() != TurnPhase::Finishing);
        if !open {
            return Ok(());
        }
        let command = self.turn_ended(turn, "the provider session ended".to_owned());
        self.record(&command).await
    }

    /// Commits an engine fact under a fresh id, logging a refusal.
    async fn record(&mut self, command: &EngineCommand) -> Result<(), Fatal> {
        if let Outcome::Rejected(rejection) = self
            .commit(Id::fresh(), |s| s.decide_engine(command))
            .await?
        {
            tracing::warn!(thread = %self.id, %rejection, ?command, "refused an engine fact");
        }
        Ok(())
    }
}

/// How an effect is carried out.
enum Handout {
    /// By the runner, in order.
    Job(Job),
    /// By the runner, cutting through what it is doing.
    Interrupt(Interrupt),
    /// By a checkpoint task of its own.
    Settle(TurnId),
    /// By a memory call on a task of its own.
    Remember(RememberJob),
    /// By recording facts on the thread's own stream, at once, as one batch.
    Facts(Vec<EngineCommand>),
}

/// What carrying out `effect` takes, from the thread's state. `None` when
/// the effect no longer applies, as after recovery settled its turn.
fn handout(
    id: ThreadId,
    state: &ThreadStream,
    drivers: &BTreeMap<ProviderInstanceId, Arc<dyn ProviderDriver>>,
    effect: Effect,
) -> Option<Handout> {
    let thread = state.thread()?;
    match (effect.kind, effect.subject) {
        (Kind::StartTurn, Subject::Turn(turn)) => {
            let t = thread
                .turn(turn)
                .filter(|t| t.phase() == TurnPhase::Starting)?;
            let settings = t.settings()?.clone();
            // Only the instance that issued a reference can resume it, and
            // only if it says it can resume at all.
            let native = drivers
                .get(&settings.provider)
                .filter(|d| d.capabilities().has(Feature::Resume))
                .and_then(|_| thread.resumable_by(&settings.provider))
                .cloned();
            let ItemContent::UserMessage(message) = thread.item(t.prompt())?.content().clone()
            else {
                return None;
            };
            Some(Handout::Job(Job::StartTurn {
                effect,
                provider: settings.provider,
                role: thread.role(),
                input: TurnInput {
                    thread: id,
                    turn,
                    message,
                    model: settings.model,
                    permission_mode: settings.permission_mode,
                },
                native,
            }))
        }
        (Kind::Interrupt, Subject::Turn(turn)) => thread
            .turn(turn)
            .filter(|t| t.phase().is_in_flight())
            .map(|_| Handout::Interrupt(Interrupt { effect, turn })),
        (Kind::Answer, Subject::Request(request)) => {
            let r = thread.request(request)?;
            let RequestResolution::Answered { answer } = r.resolution()? else {
                return None;
            };
            // Only a turn that still runs waits on the answer.
            thread
                .turn(r.turn())
                .filter(|t| matches!(t.phase(), TurnPhase::Running | TurnPhase::WaitingOnUser))?;
            Some(Handout::Job(Job::Answer {
                effect,
                turn: r.turn(),
                request,
                answer: answer.clone(),
            }))
        }
        (Kind::Settle, Subject::Turn(turn)) => thread
            .turn(turn)
            .filter(|t| t.phase() == TurnPhase::Finishing)
            .map(|_| Handout::Settle(turn)),
        (Kind::ArchiveStanding, Subject::Bot(_)) => {
            Some(Handout::Facts(vec![EngineCommand::ArchiveReplaced]))
        }
        _ => None,
    }
}

/// The events that end a thread's work: each queued turn cancelled and the
/// turn in flight interrupted.
fn work_stopped(state: &ThreadStream) -> Vec<botd_domain::ThreadEvent> {
    let Some(thread) = state.thread() else {
        return Vec::new();
    };
    let mut scratch = state.clone();
    let mut events = Vec::new();
    let queued = thread
        .turns()
        .iter()
        .filter(|t| t.phase() == TurnPhase::Queued)
        .map(botd_domain::Turn::id);
    let in_flight = thread.in_flight_turn().map(botd_domain::Turn::id);
    let commands = queued
        .map(|turn| ThreadCommand::CancelQueuedTurn { turn })
        .chain(in_flight.map(|turn| ThreadCommand::Interrupt { turn }));
    for command in commands {
        for event in scratch.decide(&command).unwrap_or_default() {
            if scratch.apply(&event, now()).is_ok() {
                events.push(event);
            }
        }
    }
    events
}

/// Refuses a client command that the provider instance it needs does not
/// allow, as the instance's declared capabilities say.
fn allowed(
    state: &ThreadStream,
    command: &ThreadCommand,
    shared: &Shared,
) -> Result<(), Rejection> {
    let current = || state.thread().map(|t| t.provider().clone());
    let (provider, needs) = match command {
        ThreadCommand::Create { spec } => (
            Some(spec.provider.clone()),
            Some(Capability::PermissionMode {
                mode: spec.permission_mode,
            }),
        ),
        ThreadCommand::SetPermissionMode { mode } => {
            (current(), Some(Capability::PermissionMode { mode: *mode }))
        }
        ThreadCommand::SendMessage { .. } => (current(), None),
        _ => (None, None),
    };
    let Some(provider) = provider else {
        return Ok(());
    };
    let Some(driver) = shared.drivers.get(&provider) else {
        return Err(Rejection::ProviderNotConfigured { provider });
    };
    match needs {
        Some(capability) if !driver.capabilities().declares(capability) => {
            Err(Rejection::ProviderLacks {
                provider,
                capability,
            })
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
