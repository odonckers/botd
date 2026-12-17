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

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    Capability, CommandId, EngineCommand, Event, Feature, ItemContent, ProviderInstanceId,
    RecordedEvent, Rejection, RequestResolution, Sequence, StreamId, StreamVersion, ThreadCommand,
    ThreadEvent, ThreadId, ThreadStream, Timestamp, TurnCheckpoint, TurnId, TurnOutcome, TurnPhase,
};
use botd_provider::{ProviderDriver, ProviderEvent, TurnInput};
use botd_store::{Batch, CommitError, Decision, NewStep, Outcome, PendingEffect, Via};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::effects::{self, Effect, Kind, Subject};
use crate::runner::{Answered, Done, Interrupt, Job, Report, Runner, RunnerHandle};
use crate::steps;
use crate::store::CommitFailure;
use crate::{EngineError, Shared, now};

/// How often a commit whose outcome is unknown is retried under its own id
/// before the actor stops.
const STORAGE_RETRIES: u32 = 3;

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
    Settled {
        effect: Effect,
        checkpoint: TurnCheckpoint,
    },
    Shutdown {
        done: oneshot::Sender<()>,
    },
}

impl Msg {
    /// Answers a message no actor will handle: a client hears to retry.
    pub(crate) fn refuse(self) {
        match self {
            Self::Client { reply, .. } => {
                let _ = reply.send(Err(EngineError::Unavailable));
            }
            Self::Shutdown { done } => {
                let _ = done.send(());
            }
            // The store still holds the effect pending; the next actor
            // picks it up.
            Self::Settled { .. } => {}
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

/// A batch's command id, which says whether a refusal is kept in its
/// receipt.
#[derive(Clone, Copy)]
enum Id {
    /// A client's. A retry under it gets the same answer.
    Client(CommandId),
    /// An effect's. Its receipt, refusal or not, completes the effect.
    Effect(CommandId),
    /// Derived by the engine for a step it takes again under the same id,
    /// as starting a turn or recovering one. A kept refusal would answer
    /// every later attempt at the step.
    Derived(CommandId),
    /// Fresh, for a provider or engine fact no one retries.
    Fresh(CommandId),
}

impl Id {
    fn fresh() -> Self {
        Self::Fresh(CommandId::from_uuid(Uuid::now_v7()))
    }

    const fn command(self) -> CommandId {
        match self {
            Self::Client(id) | Self::Effect(id) | Self::Derived(id) | Self::Fresh(id) => id,
        }
    }

    const fn keeps_refusals(self) -> bool {
        matches!(self, Self::Client(_) | Self::Effect(_))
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
                id,
                state,
                shared: Arc::clone(&shared),
                me: me.clone(),
                runner,
                todo: VecDeque::new(),
                running: BTreeSet::new(),
                settling: Vec::new(),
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
            Msg::Client { reply, .. } => {
                let _ = reply.send(Err(EngineError::ThreadStopped(reason.to_owned())));
            }
            Msg::Shutdown { done } => {
                let _ = done.send(());
                return;
            }
            Msg::Settled { .. } => {}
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
                let described = serde_json::to_value(&command).ok();
                let result = self
                    .commit_described(Id::Client(id), described.as_ref(), |s| {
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
                        self.shared.steps.record(
                            NewStep::point(
                                "command.refused",
                                format!("refused: command id {id} was already used on {stream}"),
                            )
                            .on_thread(self.id)
                            .via(Via::User)
                            .with_body(serde_json::json!({
                                "command_id": id,
                                "reason": "command_id_taken",
                                "stream": stream,
                                "command": described,
                            })),
                        );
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
            Msg::Settled { effect, checkpoint } => {
                let Subject::Turn(turn) = effect.subject else {
                    return Ok(());
                };
                self.running.remove(&effect.id);
                let command = EngineCommand::SettleTurn { turn, checkpoint };
                self.record_done(effect, Some(command)).await?;
            }
            Msg::Shutdown { .. } => {}
        }
        Ok(())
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
            Report::Event(event) => self.ingest(event).await?,
            Report::Done { effect, done } => {
                self.running.remove(&effect.id);
                let command = self.ended_by(effect, done);
                self.record_done(effect, command).await?;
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

    /// Hands an effect out, or records it done when the stream shows it is
    /// no longer needed.
    async fn start(&mut self, effect: Effect) -> Result<(), Fatal> {
        if !self.running.insert(effect.id) {
            return Ok(());
        }
        let Some(handout) = handout(self.id, &self.state, &self.shared.drivers, effect) else {
            self.running.remove(&effect.id);
            self.record_done(effect, None).await?;
            return Ok(());
        };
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
        }
        Ok(())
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

    async fn record_done(
        &mut self,
        effect: Effect,
        command: Option<EngineCommand>,
    ) -> Result<(), Fatal> {
        self.commit(Id::Effect(effect.id), |s| match &command {
            Some(command) => s.decide_engine(command),
            None => Ok(vec![]),
        })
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

    /// Decides with `decide` against the current state and commits the
    /// result under `id`: the events and the effects they owe, or the
    /// rejection if `id` keeps refusals. Publishes the events once
    /// committed and queues the effects.
    ///
    /// When the store's outcome is unknown, the state is reloaded from the
    /// log and the same id is committed again: if the first attempt landed,
    /// the receipt answers and nothing is decided twice. When the store
    /// refuses the batch, nothing was written; the state is reloaded and
    /// the refusal returned for the caller to judge.
    async fn commit(
        &mut self,
        id: Id,
        decide: impl Fn(&ThreadStream) -> Result<Vec<ThreadEvent>, Rejection>,
    ) -> Result<Outcome, CommitFailure> {
        self.commit_described(id, None, decide).await
    }

    /// [`commit`](Self::commit) for a client's command, with the command as
    /// the client sent it, which a refusal's step shows.
    ///
    /// The steps the events stand for, and the step of a refusal, commit
    /// with the batch. A refusal the batch does not keep ([`Id::keeps_refusals`])
    /// is recorded as a step on its own, since no batch carries it.
    async fn commit_described(
        &mut self,
        id: Id,
        described: Option<&serde_json::Value>,
        decide: impl Fn(&ThreadStream) -> Result<Vec<ThreadEvent>, Rejection>,
    ) -> Result<Outcome, CommitFailure> {
        let command = id.command();
        let mut unknown = false;
        for attempt in 0..=STORAGE_RETRIES {
            let (decision, owed, steps) = match decide(&self.state) {
                Ok(events) => {
                    let owed = effects::owed(self.id, &events);
                    let rows = effects::rows(self.id, &owed);
                    let steps = self.shared.steps.for_events(self.id, &self.state, &events);
                    (
                        Decision::Accept {
                            events: events.clone(),
                            effects: rows,
                        },
                        Some((events, owed)),
                        steps,
                    )
                }
                Err(rejection) if !id.keeps_refusals() => {
                    self.shared
                        .steps
                        .record(steps::refused_step(self.id, command, described, &rejection));
                    return Ok(Outcome::Rejected(rejection));
                }
                Err(rejection) => {
                    let step = self
                        .shared
                        .steps
                        .refusal(self.id, command, described, &rejection);
                    (Decision::Reject(rejection), None, vec![step])
                }
            };
            let before = self.state.version();
            let state = std::mem::replace(&mut self.state, ThreadStream::new(self.id));
            let recorded_at = now();
            let batch = Batch {
                command,
                recorded_at,
                steps,
                decision,
            };
            let result = self
                .shared
                .store
                .commit(state, batch)
                .await
                .map_err(|_| CommitFailure::Storage)?;
            match result {
                Ok(committed) => {
                    self.state = committed.state;
                    if committed.duplicate {
                        if unknown {
                            // The first attempt landed; pick up what it owes.
                            self.resume_pending().await?;
                        }
                    } else if let (Some((events, owed)), Outcome::Accepted { events: seqs }) =
                        (owed, &committed.outcome)
                    {
                        self.publish(command, recorded_at, before, seqs.start, events);
                        self.todo.extend(owed);
                    }
                    return Ok(committed.outcome);
                }
                Err(CommitFailure::Storage) => {
                    tracing::warn!(thread = %self.id, %command, attempt, "a commit failed; retrying under the same id");
                    unknown = true;
                    self.reload().await?;
                    tokio::time::sleep(Duration::from_millis(50 << attempt)).await;
                }
                Err(CommitFailure::Refused(e)) => {
                    tracing::warn!(thread = %self.id, %command, error = %e, "the store refused a batch");
                    self.reload().await?;
                    return Err(CommitFailure::Refused(e));
                }
            }
        }
        Err(CommitFailure::Storage)
    }

    async fn reload(&mut self) -> Result<(), CommitFailure> {
        let id = self.id;
        match self.shared.store.run(move |s| s.read(|r| r.load(id))).await {
            Ok(Ok(state)) => {
                self.state = state;
                Ok(())
            }
            _ => Err(CommitFailure::Storage),
        }
    }

    /// Queues every pending effect of this thread, and says how many. The
    /// store keeps one queue for every stream, so it is read page by page
    /// to the end.
    async fn resume_pending(&mut self) -> Result<usize, CommitFailure> {
        let mine = StreamId::Thread(self.id);
        let mut after = None;
        let mut found = 0;
        loop {
            let page: Vec<PendingEffect> = self
                .shared
                .store
                .run(move |s| s.read(|r| r.pending_effects(after, botd_store::MAX_PAGE)))
                .await
                .map_err(|_| CommitFailure::Storage)?
                .map_err(|_| CommitFailure::Storage)?;
            let Some(last) = page.last() else {
                return Ok(found);
            };
            after = Some(last.position);
            for pending in page.iter().filter(|p| p.target == mine) {
                found += 1;
                if let Some(effect) = Effect::from_pending(pending) {
                    self.todo.push_back(effect);
                } else {
                    tracing::warn!(
                        thread = %self.id,
                        kind = %pending.kind.0,
                        "left a pending effect this build does not know"
                    );
                }
            }
        }
    }

    /// Publishes committed events stamped as the log keeps them, so a
    /// subscriber folds the same timestamps a later read returns.
    fn publish(
        &self,
        id: CommandId,
        recorded_at: Timestamp,
        before: StreamVersion,
        first: Sequence,
        events: Vec<ThreadEvent>,
    ) {
        let recorded: Arc<[RecordedEvent]> = events
            .into_iter()
            .enumerate()
            .map(|(n, event)| {
                let n = n as u64;
                RecordedEvent {
                    sequence: Sequence(first.0 + n),
                    version: StreamVersion(before.0 + n + 1),
                    command: id,
                    recorded_at,
                    event: Event::Thread {
                        thread: self.id,
                        event,
                    },
                }
            })
            .collect();
        let _ = self.shared.committed.send(recorded);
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
        _ => None,
    }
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
        ThreadCommand::Create {
            provider,
            permission_mode,
            ..
        } => (
            Some(provider.clone()),
            Some(Capability::PermissionMode {
                mode: *permission_mode,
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

/// Decides several facts as one batch, each against the state the earlier
/// ones lead to.
///
/// An event the domain decided but does not apply is a domain bug. The
/// batch is returned as far as it got, that event included; the store
/// refuses it, which stops the actor, and the next actor recovers the
/// thread.
fn decide_all(
    state: &ThreadStream,
    commands: &[EngineCommand],
) -> Result<Vec<ThreadEvent>, Rejection> {
    if let [command] = commands {
        return state.decide_engine(command);
    }
    let mut scratch = state.clone();
    let mut events = Vec::new();
    for command in commands {
        for event in scratch.decide_engine(command)? {
            let applied = scratch.apply(&event, now());
            events.push(event);
            if applied.is_err() {
                return Ok(events);
            }
        }
    }
    Ok(events)
}

#[cfg(test)]
mod tests;
