//! The thread actor: the one writer of a thread's stream.
//!
//! Client commands, settle results and the runner's reports for a thread
//! arrive on the actor's two mailboxes, and the actor handles them one at a
//! time. Each becomes one batch, decided by the domain against the actor's
//! copy of the stream state and committed through the store thread. The
//! copy is the state the log folds to: the actor holds nothing the log
//! cannot rebuild. What the harness session is doing is the runner's to
//! know ([`crate::runner`]).
//!
//! The control mailbox (client commands, settle results, shutdown) is read
//! before the runner's reports (harness events, effect results, a
//! session's end), so a command never waits behind a harness's backlog.
//! The report mailbox is bounded, which is what slows a harness that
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
mod decisions;
mod handoff;
mod handout;
mod inbox;
mod memory;
mod order;
mod owner_task;

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    Address, Attention, BotEngineCommand, Capability, CommandId, EngineCommand, Origin, Rejection,
    StepKind, ThreadCommand, ThreadId, ThreadRole, ThreadStream, TurnCheckpoint, TurnId,
    TurnOutcome, TurnPhase, Withdraw,
};
use botd_harness::HarnessEvent;
use botd_store::{CommitError, EventRef, Outcome};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use self::commit::{Id, Who, decide_all};
use self::handout::{Handout, handout};
use self::inbox::Redelivery;
pub(crate) use self::memory::Remembered;
use crate::effects::{self, Effect, Kind, Subject};
use crate::runner::{Answered, Done, Report, Runner, RunnerHandle};
use crate::steps::Whose;
use crate::store::CommitFailure;
use crate::{EngineError, Shared, now};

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
    Inspect(oneshot::Sender<Option<(TurnId, botd_domain::TurnObservation)>>),
    Client {
        id: CommandId,
        command: ThreadCommand,
        /// What the server made of the connection the command came on.
        origin: Origin,
        reply: oneshot::Sender<Result<Outcome, EngineError>>,
    },
    /// A fact the engine records on the thread on behalf of a caller that is
    /// not the thread's own: a message from another thread of the bot.
    Engine {
        id: CommandId,
        command: EngineCommand,
        /// What the caller, a tool call or an effect, made of itself.
        origin: Origin,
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
    /// What came of a step the person approved, or `None` when botd could
    /// not try it.
    Released {
        effect: Effect,
        said: Option<String>,
    },
    Shutdown {
        done: oneshot::Sender<()>,
    },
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
            Self::Inspect(_)
            | Self::Settled { .. }
            | Self::Remembered { .. }
            | Self::Released { .. } => {}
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

impl From<EngineError> for Fatal {
    fn from(_: EngineError) -> Self {
        Self::Storage
    }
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
    observation: Option<(TurnId, botd_domain::TurnObservation)>,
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
    /// Whom the latest turn of the thread works for: the chain of the
    /// message or inbox item the turn answers, bound when the turn starts.
    /// What the daemon and the agent write while it runs act for it.
    chain: Vec<Address>,
    /// The bot's address, which what its agent writes is by. `None` for a
    /// session, whose agent has no address of its own.
    author: Option<Address>,
}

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
                observation: None,
                id,
                state,
                shared: Arc::clone(&shared),
                me: me.clone(),
                runner,
                todo: VecDeque::new(),
                running: BTreeSet::new(),
                settling: Vec::new(),
                redelivery: Redelivery::default(),
                chain: Vec::new(),
                author: None,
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
            Msg::Inspect(_)
            | Msg::Settled { .. }
            | Msg::Remembered { .. }
            | Msg::Released { .. } => {}
        }
    }
}

/// Answers the caller of a command with how its commit went. A refusal that
/// is the caller's own mistake, written nowhere and leaving the actor's state
/// the log's, ends with the answer; any other failure stops the actor.
fn answer(
    id: CommandId,
    result: Result<Outcome, CommitFailure>,
    reply: oneshot::Sender<Result<Outcome, EngineError>>,
) -> Result<(), Fatal> {
    let failure = match result {
        Ok(outcome) => {
            let _ = reply.send(Ok(outcome));
            return Ok(());
        }
        Err(failure) => failure,
    };
    match failure {
        CommitFailure::Refused(CommitError::CommandIdTaken { stream, .. }) => {
            let _ = reply.send(Err(EngineError::CommandIdTaken { stream }));
            Ok(())
        }
        // The command owes an effect under the caller's own id: only an id
        // in the engine's space does that.
        CommitFailure::Refused(CommitError::EffectIdTaken(taken)) if taken == id => {
            let _ = reply.send(Err(EngineError::ReservedCommandId(id)));
            Ok(())
        }
        failure => {
            let fatal = Fatal::from(failure);
            let _ = reply.send(Err(match &fatal {
                Fatal::Storage => EngineError::Unavailable,
                Fatal::Refused(reason) => EngineError::Refused(reason.clone()),
            }));
            Err(fatal)
        }
    }
}

impl Actor {
    /// Does for the thread what boot does: settles a turn left in flight,
    /// then picks up the thread's pending effects.
    async fn start_up(&mut self) -> Result<Started, Fatal> {
        self.refresh_author().await?;
        if let Some(turn) = self.in_flight() {
            self.chain = self
                .shared
                .chain_of(self.id, EventRef::TurnStarting(turn))
                .await?;
        }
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
                    Some(Msg::Inspect(reply)) => {
                        // Reads never drive effects. If the runner already has
                        // updates queued we cannot certify freshness.
                        let current = self.observation.as_ref().filter(|(turn, _)|
                            reports.is_empty() && !reports.is_closed() && self.observing(*turn));
                        let _ = reply.send(current.cloned());
                        continue;
                    }
                    Some(msg) => self.handle(msg).await,
                    // The actor holds a sender itself, so this never happens.
                    None => return Stop::Fatal(Fatal::Storage),
                },
                Some(report) = reports.recv() => self.on_report(report).await,
            };
            if let Err(fatal) = step {
                return Stop::Fatal(fatal);
            }
            if self
                .observation
                .as_ref()
                .is_some_and(|(turn, _)| !self.observing(*turn))
            {
                self.observation = None;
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
            Msg::Client {
                id,
                command,
                origin,
                reply,
            } => {
                let shared = Arc::clone(&self.shared);
                let result = self
                    .commit(Id::Client(id, &command), Who::Given(&origin), |s| {
                        check_client_delivery(s, &command, &shared)?;
                        let events = s.decide(&command)?;
                        allowed(s, &command, &shared)?;
                        Ok(events)
                    })
                    .await;
                answer(id, result, reply)?;
            }
            Msg::Engine {
                id,
                command,
                origin,
                reply,
            } => {
                let shared = Arc::clone(&self.shared);
                let result = match self.refused_beforehand(&command).await? {
                    Some(rejection) => Ok(Outcome::Rejected(rejection)),
                    None => {
                        self.commit(Id::Derived(id), Who::Given(&origin), |s| {
                            check_bot_delivery(s, &command, &origin, &shared)?;
                            s.decide_engine(&command)
                        })
                        .await
                    }
                };
                answer(id, result, reply)?;
            }
            Msg::Resume { done } => {
                self.resume_pending().await?;
                self.drain().await?;
                let _ = done.send(Ok(()));
            }
            Msg::Remembered { effect, outcome } => self.remembered(effect, outcome).await?,
            Msg::Released { effect, said } => self.released(effect, said).await?,
            Msg::Settled { effect, checkpoint } => {
                let Subject::Turn(turn) = effect.subject else {
                    return Ok(());
                };
                self.running.remove(&effect.id);
                let command = EngineCommand::SettleTurn { turn, checkpoint };
                self.record_done(&effect, &[command]).await?;
            }
            Msg::Inspect(_) | Msg::Shutdown { .. } => {}
        }
        Ok(())
    }

    /// Whose steps this thread's are, when they are by `origin`.
    fn whose(&self, origin: &Origin) -> Whose {
        Whose::new(self.id, self.role(), origin.clone())
    }

    /// The turn in flight, if there is one.
    fn in_flight(&self) -> Option<TurnId> {
        self.state
            .thread()
            .and_then(|t| t.in_flight_turn())
            .map(botd_domain::Turn::id)
    }

    /// Takes the address of the thread's bot from the bot's own stream, the
    /// record of its name, so a bot whose file is gone keeps its address. A
    /// name that cannot be a bot's address stops the actor.
    async fn refresh_author(&mut self) -> Result<(), Fatal> {
        let Some(bot) = self.role().bot() else {
            self.author = None;
            return Ok(());
        };
        let state = self.bot_stream(bot).await?;
        let name = state
            .bot()
            .map(|b| b.name().clone())
            .ok_or_else(|| Fatal::Refused(format!("the bot {bot} of this thread has no record")))?;
        self.author = Some(self.shared.identity.bot(&name).map_err(Fatal::Refused)?);
        Ok(())
    }

    fn role(&self) -> ThreadRole {
        self.state
            .thread()
            .map_or(ThreadRole::Session, botd_domain::Thread::role)
    }

    /// Records that a turn will not be remembered, and why.
    fn record_dropped(&self, effect: &Effect, why: &str) {
        self.shared.steps.record(self.dropped_step(effect, why));
    }

    fn dropped_step(&self, effect: &Effect, why: &str) -> botd_store::NewStep {
        tracing::warn!(thread = %self.id, %why, "a turn was not remembered");
        let whose = Whose::new(self.id, self.role(), effect.origin.clone());
        let mut step = whose.point(
            StepKind::BotRememberDropped,
            format!("not remembered: {why}"),
        );
        if let Subject::Turn(turn) = effect.subject {
            step = step.in_turn(turn);
        }
        step
    }

    async fn on_report(&mut self, report: Report) -> Result<(), Fatal> {
        match report {
            Report::Bound {
                profile,
                native,
                recorded,
            } => {
                self.record(&EngineCommand::BindNativeThread { profile, native })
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
                // The server answered, so what said it could not be reached
                // is no longer true.
                self.memory_reached().await?;
                let _ = recorded.send(());
            }
            Report::MemoryMissing(fault) => self.memory_missing(&fault).await?,
            Report::Event(event) => self.ingest(event).await?,
            Report::Done { effect, done } => {
                self.running.remove(&effect.id);
                let commands: Vec<EngineCommand> =
                    self.ended_by(&effect, done).into_iter().collect();
                self.record_done(&effect, &commands).await?;
            }
            Report::Ended { left_open } => {
                self.observation = None;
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
        if let Outcome::Rejected(rejection) = self
            .commit(id, Who::Daemon, |s| s.decide_engine(&command))
            .await?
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
            // Delivery and starting are separate commits. Recovery can
            // reach this queue without visiting deliver_inbox again.
            let origin = self
                .shared
                .origin_of(self.id, EventRef::TurnQueued(next))
                .await?;
            if self.restricted_work(next, origin.as_ref()).await? {
                let id = Id::Derived(effects::derived("deny.peer", self.id, next.as_uuid()));
                let cancel = ThreadCommand::CancelQueuedTurn { turn: next };
                if let Outcome::Rejected(reason) =
                    self.commit(id, Who::Daemon, |s| s.decide(&cancel)).await?
                {
                    return Err(Fatal::Refused(reason.to_string()));
                }
                continue;
            }
            let id = Id::Derived(effects::derived("start", self.id, next.as_uuid()));
            let command = EngineCommand::StartTurn { turn: next };
            let chain = self.shared.identity.acting_for(origin.as_ref());
            self.refresh_author().await?;
            if let Outcome::Rejected(rejection) = self
                .commit(id, Who::DaemonFor(chain.clone()), |s| {
                    s.decide_engine(&command)
                })
                .await?
            {
                tracing::error!(thread = %self.id, turn = %next, %rejection, "the next turn was refused");
                return Ok(());
            }
            self.chain = chain;
        }
    }

    fn foreign_origin(&self, origin: &Origin) -> bool {
        let here = self.shared.identity.daemon();
        origin.author().daemon_name() != here
            || origin
                .on_behalf_of()
                .iter()
                .any(|actor| actor.daemon_name() != here)
    }

    async fn restricted_work(&self, turn: TurnId, queued: Option<&Origin>) -> Result<bool, Fatal> {
        if queued.is_some_and(|origin| self.foreign_origin(origin)) {
            return Ok(true);
        }
        self.restricted_turn(turn).await
    }

    /// Hands an effect out, or records it done when the stream shows it is
    /// no longer needed.
    async fn start(&mut self, effect: Effect) -> Result<(), Fatal> {
        if !self.running.insert(effect.id) {
            return Ok(());
        }
        let handed = match (effect.kind, effect.subject) {
            (Kind::Remember, Subject::Turn(turn)) => self
                .remembering(turn, &effect)
                .await?
                .map(Handout::Remember),
            (Kind::OpenThread, Subject::Bot(bot)) => self.opening(bot).await?.map(Handout::Facts),
            (Kind::InboxQueue, about) => self.queueing(about).await?.map(Handout::fact),
            (Kind::WorkerResult, Subject::Worker { thread, turn }) => {
                self.resulting(&effect, thread, turn).await?
            }
            (Kind::CaptureCheck, Subject::Turn(turn)) => {
                self.checking(turn).await?.map(Handout::fact)
            }
            (Kind::WithdrawTask, Subject::Task(task)) => {
                Some(Handout::fact(EngineCommand::WithdrawDecisions {
                    scope: Withdraw::Task { task },
                }))
            }
            (Kind::WithdrawCapture, Subject::Capture(capture)) => {
                Some(Handout::fact(EngineCommand::WithdrawDecisions {
                    scope: Withdraw::Attention {
                        cause: Attention::CaptureUnfiled { capture },
                    },
                }))
            }
            (Kind::ArchiveStanding, Subject::Bot(bot)) => Some(self.archiving(bot).await?),
            (Kind::OwnerTaskResult, Subject::Decision(decision)) => {
                self.worker_receipt(decision).await?
            }
            (Kind::OwnerTaskResult, Subject::Turn(turn)) => self.owner_task_result(turn).await?,
            (Kind::TaskTaken, Subject::Task(task)) => self
                .role()
                .standing_bot()
                .map(|bot| Handout::BotFact(bot, BotEngineCommand::StartTask { task })),
            (Kind::WorkerStop, Subject::Task(_)) => Some(Handout::fact(EngineCommand::StopWork)),
            (Kind::HandOff, Subject::Task(handed)) => self.handing_off(&effect, handed).await?,
            (Kind::HandBack, Subject::Task(task)) => self.handing_back(task).await?,
            (Kind::HandedReport, Subject::Task(handed)) => self
                .handed_report(&effect, handed)
                .await?
                .map(Handout::fact),
            (Kind::OrderReport, Subject::Task(task)) => {
                self.order_report(&effect, task).await?.map(Handout::fact)
            }
            (Kind::Release, Subject::Decision(decision)) => {
                self.releasing(decision).map(Handout::Release)
            }
            _ => handout(self.id, &self.state, &self.shared.drivers, effect.clone()),
        };
        let Some(handout) = handed else {
            self.running.remove(&effect.id);
            self.record_done(&effect, &[]).await?;
            return Ok(());
        };
        if matches!(
            handout,
            Handout::Job(_) | Handout::Interrupt(_) | Handout::Settle(_) | Handout::Release(_)
        ) {
            self.count_attempt(&effect).await;
        }
        match handout {
            Handout::Job(job) => self.runner.job(job),
            Handout::Interrupt(interrupt) => self.runner.interrupt(interrupt),
            Handout::Settle(turn) => self.settle(effect, turn),
            Handout::Remember(job) => self.remember(effect, job).await?,
            Handout::Release(job) => self.release(effect, job),
            Handout::Facts(commands) => {
                self.running.remove(&effect.id);
                self.record_done(&effect, &commands).await?;
            }
            Handout::BotFact(bot, command) => {
                self.running.remove(&effect.id);
                self.record_bot_fact(&effect, bot, command).await?;
            }
            Handout::Defer => {
                self.running.remove(&effect.id);
                self.try_again_later();
            }
        }
        Ok(())
    }

    /// Counts a try at an effect that a task of its own carries out.
    async fn count_attempt(&self, effect: &Effect) {
        let at = now();
        let id = effect.id;
        let counted = self
            .shared
            .store
            .run(move |s| s.record_effect_attempt(id, at, None))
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

    /// The fact a runner's result records: the end of a turn the harness
    /// could not carry on with, or nothing.
    fn ended_by(&self, effect: &Effect, done: Done) -> Option<EngineCommand> {
        let (turn, reason) = match (done, effect.subject) {
            (Done::Started(Err(reason)), Subject::Turn(turn)) => {
                tracing::warn!(thread = %self.id, turn = %turn, %reason, "the turn did not start");
                (turn, reason)
            }
            (Done::Answered(Answered::Refused(reason)), Subject::Request(request)) => {
                tracing::warn!(thread = %self.id, request = %request, %reason, "the harness did not take an answer");
                let turn = self.state.thread()?.request(request)?.turn();
                (
                    turn,
                    format!("the harness did not take the answer: {reason}"),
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
        effect: &Effect,
        commands: &[EngineCommand],
    ) -> Result<(), Fatal> {
        let origin = effect.origin.clone();
        self.commit(Id::Effect(effect.id), Who::Given(&origin), |s| {
            decide_all(s, commands)
        })
        .await?;
        Ok(())
    }

    /// The engine ends a turn the harness could not carry on with:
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

    fn observing(&self, turn: TurnId) -> bool {
        self.state
            .thread()
            .filter(|t| t.role().is_session() && !t.is_archived())
            .and_then(|t| t.in_flight_turn())
            .is_some_and(|t| {
                t.id() == turn
                    && !t.interrupt_requested()
                    && matches!(t.phase(), TurnPhase::Running | TurnPhase::WaitingOnUser)
            })
    }

    async fn ingest(&mut self, event: HarnessEvent) -> Result<(), Fatal> {
        if let Some(other) = event.thread().filter(|t| *t != self.id) {
            tracing::warn!(
                thread = %self.id,
                other = %other,
                ?event,
                "dropped an event for another thread"
            );
            return Ok(());
        }
        match event {
            HarnessEvent::CapabilitiesObserved {
                turn, observation, ..
            } => {
                if self.observing(turn) {
                    self.observation = Some((turn, observation));
                }
                return Ok(());
            }
            HarnessEvent::TurnEnded { turn, .. } if self.in_flight() == Some(turn) => {
                self.observation = None;
            }
            HarnessEvent::Status(
                botd_harness::SessionStatus::Stopped | botd_harness::SessionStatus::Error,
            ) => self.observation = None,
            _ => {}
        }
        if let HarnessEvent::Delta(delta) = event {
            let _ = self.shared.deltas.send(delta);
            return Ok(());
        }
        let commands = event.engine_commands();
        if !commands.is_empty()
            && let Outcome::Rejected(rejection) = self
                .commit(Id::fresh(), Who::Harness, |s| decide_all(s, &commands))
                .await?
        {
            tracing::warn!(thread = %self.id, %rejection, ?event, "refused a harness event");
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
        let command = self.turn_ended(turn, "the harness session ended".to_owned());
        self.record(&command).await
    }

    /// Commits an engine fact under a fresh id, logging a refusal.
    async fn record(&mut self, command: &EngineCommand) -> Result<(), Fatal> {
        if let Outcome::Rejected(rejection) = self
            .commit(Id::fresh(), Who::Daemon, |s| s.decide_engine(command))
            .await?
        {
            tracing::warn!(thread = %self.id, %rejection, ?command, "refused an engine fact");
        }
        Ok(())
    }
}

/// A client command can never speak as a bot, even on a local socket.
/// Fixed approval choices remain administration. Free text is a message.
fn check_client_delivery(
    state: &ThreadStream,
    command: &ThreadCommand,
    shared: &Shared,
) -> Result<(), Rejection> {
    use botd_domain::{DecisionAnswer, RequestAnswer};
    if matches!(
        command,
        ThreadCommand::SendMessage { .. }
            | ThreadCommand::AnswerDecision {
                answer: DecisionAnswer::Text { .. },
                ..
            }
            | ThreadCommand::AnswerRequest {
                answer: RequestAnswer::Answers { .. },
                ..
            }
    ) && let Some(bot) = state.thread().and_then(|t| t.role().bot())
        && !shared.bots.directory().human_target(bot)
    {
        return Err(Rejection::NotCreated);
    }
    Ok(())
}

/// Recheck after the tool's asynchronous work, at the receiving actor.
/// The source is minted by the tool endpoint from the authenticated seat.
fn check_bot_delivery(
    state: &ThreadStream,
    command: &EngineCommand,
    origin: &Origin,
    shared: &Shared,
) -> Result<(), Rejection> {
    use botd_domain::InboxSource;
    let EngineCommand::QueueInbox {
        source: InboxSource::BotMessage { from } | InboxSource::Escalation { from },
        ..
    } = command
    else {
        return Ok(());
    };
    // message_session uses the same inbox source for a plain session.
    let to = match state.thread().map(botd_domain::Thread::role) {
        Some(ThreadRole::Session) => return Ok(()),
        Some(ThreadRole::Standing { bot }) => bot,
        _ => return Err(Rejection::NotCreated),
    };
    let directory = shared.bots.directory();
    let recipient = directory.unique(to).ok_or(Rejection::NotCreated)?;
    if recipient.internal() {
        let sender = directory.unique(*from).ok_or(Rejection::NotCreated)?;
        if !directory.authenticated_sender(*from, &shared.identity, origin)
            || !directory.admits(*from, to)
            || (matches!(
                command,
                EngineCommand::QueueInbox {
                    source: InboxSource::Escalation { .. },
                    ..
                }
            ) && !directory.reach(sender, recipient).escalate)
        {
            return Err(Rejection::NotCreated);
        }
    }
    Ok(())
}

/// Refuses a client command that the profile it needs does not
/// allow, as the profile's declared capabilities say.
fn allowed(
    state: &ThreadStream,
    command: &ThreadCommand,
    shared: &Shared,
) -> Result<(), Rejection> {
    let current = || state.thread().map(|t| t.profile().clone());
    let (profile, needs) = match command {
        ThreadCommand::Create { spec } => (
            Some(spec.profile.clone()),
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
    let Some(profile) = profile else {
        return Ok(());
    };
    let Some(driver) = shared.drivers.get(&profile) else {
        return Err(Rejection::ProfileNotConfigured { profile });
    };
    match needs {
        Some(capability) if !driver.capabilities().declares(capability) => {
            Err(Rejection::HarnessLacks {
                profile,
                capability,
            })
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
