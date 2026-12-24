//! Carries out a thread's harness calls, and owns its harness session.
//!
//! Each thread actor has one runner. The actor decides and commits; the
//! runner does the slow work outside the stream (opening a harness
//! session, starting a turn, passing an answer, interrupting, closing) and
//! reports back, so the actor never waits on a harness.
//!
//! The runner is the only owner of the session: it holds the live session,
//! reads its events, knows which turn runs on it, and is the only one that
//! closes it. Everything it tells the actor ([`Report`]) goes on one
//! channel in the order it happened: the session's events, how each effect
//! went, and the session's end, which names the turn it left open, if any.
//! A session's end therefore reaches the actor after every event and result
//! of that session and before anything of the next one, and it can end only
//! the turn that ran on it.
//!
//! Turn starts and answers run one at a time in the order they were
//! committed. An interrupt that arrives while a call is in flight cuts the
//! call short. One that arrives while a session closes waits for the
//! close, which the call deadline bounds, and is taken before any queued
//! call. Every call has a deadline. A call that was cut, failed or
//! missed its deadline leaves the session in a state no one knows, so the
//! session is closed; for an interrupt that is the point, as closing ends
//! the turn. Events keep flowing to the actor while a call is in flight.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use botd_domain::{
    Feature, NativeThreadRef, Priming, ProfileId, ProjectStream, RequestAnswer, RequestId,
    ThreadId, ThreadRole, Tools, TurnId,
};
use botd_harness::{
    EnsureThread, HarnessError, HarnessEvent, HarnessSession, OpenSession, ThreadDisposition,
    ToolEndpoint, TurnInput,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::Shared;
use crate::bots::{self, MemoryFault};
use crate::effects::Effect;
use crate::sessions::Slot;
use crate::steps::{self, ModelWait, WaitEnd, Whose};
use crate::tools::ToolGrant;

mod owner;

/// Harness calls carried out in order.
pub(crate) enum Job {
    StartTurn {
        effect: Effect,
        profile: ProfileId,
        /// What the thread is for, which decides what its turns are given.
        role: ThreadRole,
        input: TurnInput,
        native: Option<NativeThreadRef>,
    },
    Answer {
        effect: Effect,
        turn: TurnId,
        request: RequestId,
        answer: RequestAnswer,
    },
}

/// Asks the harness to stop a turn. Cuts through a call in flight.
pub(crate) struct Interrupt {
    pub(crate) effect: Effect,
    pub(crate) turn: TurnId,
}

/// What the runner tells its actor, in the order it happened.
pub(crate) enum Report {
    /// The harness bound the thread to `native`. The runner waits for
    /// `recorded` before it starts the turn, so the binding precedes the
    /// turn's events. The wait ends without starting the turn when an
    /// interrupt arrives, when `recorded` is dropped unsent, or when the
    /// actor closes its mailbox.
    Bound {
        profile: ProfileId,
        native: NativeThreadRef,
        recorded: oneshot::Sender<()>,
    },
    /// The memory server primed the turn about to start. The runner waits
    /// for `recorded` before it starts the turn, as it does for a binding,
    /// so the record of what the turn was offered precedes the turn.
    Primed {
        turn: TurnId,
        priming: Priming,
        recorded: oneshot::Sender<()>,
    },
    /// The memory server failed the bot when asked to prime the turn about
    /// to start, in a way a person can mend. The runner does not wait for it
    /// to be recorded: memory never holds a turn up.
    MemoryMissing(MemoryFault),
    Event(HarnessEvent),
    Done {
        effect: Effect,
        done: Done,
    },
    /// The session ended. `left_open` is the turn that ran on it and that
    /// neither its harness nor an earlier [`Done`] reported ended.
    Ended {
        left_open: Option<TurnId>,
    },
}

/// How an effect went, for the actor to record.
#[derive(Debug)]
pub(crate) enum Done {
    /// The turn was handed to the harness, or why it was not. A failure
    /// ends the turn.
    Started(Result<(), String>),
    Answered(Answered),
    /// The interrupt reached the harness, its session was closed, or no
    /// session ran the turn. Each ends the turn or finds it ended.
    Interrupted,
}

#[derive(Debug)]
pub(crate) enum Answered {
    /// The harness took the answer.
    Delivered,
    /// The harness refused the answer, or the call failed or was cut. The
    /// harness no longer waits on the answer the domain holds, so this
    /// ends the turn.
    Refused(String),
    /// No session runs the request's turn: it ended, and that end was
    /// already reported. Nothing was passed on.
    NoSession,
}

/// The actor's handle on its runner.
pub(crate) struct RunnerHandle {
    jobs: mpsc::UnboundedSender<Job>,
    interrupts: mpsc::UnboundedSender<Interrupt>,
    task: JoinHandle<()>,
}

impl RunnerHandle {
    pub(crate) fn job(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    pub(crate) fn interrupt(&self, interrupt: Interrupt) {
        let _ = self.interrupts.send(interrupt);
    }

    /// Cuts short the call in flight, closes the session and waits until
    /// the runner is done, which the call deadline bounds. The actor must
    /// have closed its report mailbox first, so no report waits for room
    /// and no binding waits for its acknowledgement.
    pub(crate) async fn stop(self) {
        let Self {
            jobs,
            interrupts,
            task,
        } = self;
        drop((jobs, interrupts));
        let _ = task.await;
    }
}

/// Where a thread's session runs and what it may load and use.
struct Place {
    cwd: PathBuf,
    tools: Tools,
    /// Whether the user trusts the thread's project.
    trusted: bool,
    /// Whether the thread belongs to a bot. Direct owner profiles never
    /// receive the agent tool endpoint, even on a standing thread.
    bot: bool,
}

/// The live session and what the runner knows of it.
struct Live {
    profile: ProfileId,
    /// Whose steps the session's are.
    whose: Whose,
    /// The thread's tool kinds, read when the session opened. They never
    /// change, so they hold for every turn the session takes.
    tools: Tools,
    /// Whether the session loaded its project's own agent configuration.
    /// A session whose project's trust has changed since is not reused.
    trusted: bool,
    /// The token the session calls the agent tool endpoint with. Void once
    /// this is dropped.
    grant: Option<ToolGrant>,
    runtime: Box<dyn HarnessSession>,
    events: mpsc::Receiver<HarnessEvent>,
    state: SessionState,
}

struct SessionState {
    coordinator: Option<owner::Coordinator>,
    /// The turn started on the session that its harness has not reported
    /// ended.
    turn: Option<TurnId>,
    /// The harness said the session cannot take another turn.
    broken: bool,
    /// The session's events ended: its harness is gone.
    ended: bool,
    /// Since when no turn runs on it.
    idle_since: Instant,
    /// When the harness is working out its next move, for the record.
    wait: ModelWait,
    /// Its place under its profile's cap, given back when it is dropped.
    slot: Slot,
}

impl Live {
    /// Takes a turn: no turn runs on it, and it can take one.
    fn takes_turns(&self) -> bool {
        self.state.turn.is_none() && !self.state.broken && !self.state.ended
    }
}

/// What a call in flight came to.
enum Step<T> {
    Done(Result<T, String>),
    /// An interrupt arrived first, or the runner is stopping (`None`).
    Cut(Option<Interrupt>),
}

pub(crate) struct Runner {
    thread: ThreadId,
    shared: Arc<Shared>,
    actor: mpsc::Sender<Report>,
    session: Option<Live>,
    /// The last turn interrupted while no session ran it. A start of that
    /// turn still waiting in the queue does not reach the harness.
    interrupted: Option<TurnId>,
    /// The turn whose end the runner reports itself once the session it
    /// ran on is closed. The harness's own report of its end is dropped.
    ending: Option<TurnId>,
}

impl Runner {
    pub(crate) fn spawn(
        thread: ThreadId,
        shared: Arc<Shared>,
        actor: mpsc::Sender<Report>,
    ) -> RunnerHandle {
        let (jobs_tx, jobs) = mpsc::unbounded_channel();
        let (interrupts_tx, interrupts) = mpsc::unbounded_channel();
        let runner = Self {
            thread,
            shared,
            actor,
            session: None,
            interrupted: None,
            ending: None,
        };
        let task = tokio::spawn(runner.serve(jobs, interrupts));
        RunnerHandle {
            jobs: jobs_tx,
            interrupts: interrupts_tx,
            task,
        }
    }

    async fn serve(
        mut self,
        mut jobs: mpsc::UnboundedReceiver<Job>,
        mut interrupts: mpsc::UnboundedReceiver<Interrupt>,
    ) {
        loop {
            if self
                .session
                .as_ref()
                .is_some_and(|s| s.state.ended || s.state.broken)
            {
                self.close().await;
            }
            let idle_at = self
                .session
                .as_ref()
                .filter(|s| s.state.turn.is_none())
                .map(|s| s.state.idle_since + self.shared.timeouts.idle);
            let asked = self.session.as_ref().map(|s| s.state.slot.asked_to_close());
            tokio::select! {
                biased;
                next = interrupts.recv() => match next {
                    Some(interrupt) => self.interrupt(interrupt, &mut interrupts).await,
                    None => break,
                },
                event = next_event(self.session.as_mut()) => {
                    if let Some(live) = self.session.as_mut() {
                        match event {
                            Some(event) => forward(&self.actor, &mut live.state, event).await,
                            None => live.state.ended = true,
                        }
                    }
                }
                next = jobs.recv() => match next {
                    Some(Job::StartTurn { effect, profile, role, input, native }) => {
                        self.start_turn(effect, &profile, role, input, native, &mut interrupts).await;
                    }
                    Some(Job::Answer { effect, turn, request, answer }) => {
                        self.answer(effect, turn, request, answer, &mut interrupts).await;
                    }
                    None => break,
                },
                () = sleep_until(idle_at), if idle_at.is_some() => self.close().await,
                () = or_pending(asked) => self.close().await,
            }
        }
        self.close().await;
    }

    async fn report(&self, effect: Effect, done: Done) {
        let _ = self.actor.send(Report::Done { effect, done }).await;
    }

    /// Closes the session `turn` ran on, before the runner reports the
    /// turn ended: the turn settles, and its checkpoint is captured, only
    /// once its harness is gone. The report decides how the turn ended, so
    /// neither the harness's own report of its end nor the session's end
    /// ends it.
    async fn end_turn(&mut self, turn: TurnId) {
        if let Some(live) = self.session.as_mut()
            && live.state.turn == Some(turn)
        {
            live.state.turn = None;
        }
        self.ending = Some(turn);
        self.close().await;
        self.ending = None;
    }

    /// Runs `call` on the live session within `limit`, forwarding the
    /// session's events meanwhile. An interrupt, or the runner stopping,
    /// cuts it short.
    async fn on_session<T>(
        &mut self,
        name: &str,
        limit: Duration,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
        call: impl for<'a> FnOnce(
            &'a dyn HarnessSession,
        ) -> botd_harness::BoxFuture<'a, Result<T, HarnessError>>,
    ) -> Step<T> {
        let Some(live) = self.session.as_mut() else {
            return Step::Done(Err("the harness session is gone".to_owned()));
        };
        let Live {
            runtime,
            events,
            state,
            ..
        } = live;
        let call = within(limit, name, call(runtime.as_ref()));
        tokio::pin!(call);
        loop {
            tokio::select! {
                biased;
                next = interrupts.recv() => return Step::Cut(next),
                event = events.recv(), if !state.ended => match event {
                    Some(event) => forward(&self.actor, state, event).await,
                    None => state.ended = true,
                },
                result = &mut call => return Step::Done(result),
            }
        }
    }

    async fn start_turn(
        &mut self,
        effect: Effect,
        profile: &ProfileId,
        role: ThreadRole,
        mut input: TurnInput,
        native: Option<NativeThreadRef>,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
    ) {
        let turn = input.turn;
        let step = if self.interrupted == Some(turn) {
            Step::Done(Err("interrupted before the harness got the turn".to_owned()))
        } else {
            // Check before claiming an idle session, priming memory or opening
            // a child. A refused delivery cannot evict the owner's chat.
            match self.admit(profile, role, &mut input, interrupts).await {
                Step::Done(Err(reason)) => {
                    self.report(effect, Done::Started(Err(reason))).await;
                    return;
                }
                Step::Cut(next) => Step::Cut(next),
                Step::Done(Ok(())) => {
                    let whose = Whose::new(self.thread, role, effect.origin.clone());
                    self.try_start(profile, role, whose, input, native, interrupts)
                        .await
                }
            }
        };
        let (result, next) = match step {
            Step::Done(result) => (result, None),
            Step::Cut(next) => {
                let by = if next.is_some() {
                    "interrupted before the harness answered"
                } else {
                    "the session closed before the harness answered"
                };
                (Err(by.to_owned()), next)
            }
        };
        if result.is_err() {
            self.end_turn(turn).await;
        }
        self.report(effect, Done::Started(result)).await;
        if let Some(interrupt) = next {
            self.interrupt(interrupt, interrupts).await;
        }
    }

    async fn try_start(
        &mut self,
        profile: &ProfileId,
        role: ThreadRole,
        whose: Whose,
        input: TurnInput,
        native: Option<NativeThreadRef>,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
    ) -> Step<()> {
        let call = self.shared.timeouts.call;
        let trusted = match &self.session {
            Some(_) => self.place().await.ok().map(|place| place.trusted),
            None => None,
        };
        // A session asked to close for another thread's turn takes no
        // further turn. The claim comes last: it marks the session busy.
        let reusable = self.session.as_ref().is_some_and(|live| {
            &live.profile == profile
                && !self
                    .shared
                    .drivers
                    .get(profile)
                    .is_some_and(|d| d.answers_owner_tasks())
                && live.takes_turns()
                && Some(live.trusted) == trusted
                && live.state.slot.claim()
        });
        if !reusable {
            self.close().await;
            let opened = tokio::select! {
                biased;
                next = interrupts.recv() => return Step::Cut(next),
                opened = self.open(profile, &whose) => opened,
            };
            if let Err(e) = opened {
                return Step::Done(Err(e));
            }
        }
        let Some(live) = self.session.as_mut() else {
            return Step::Done(Err("the harness session is gone".to_owned()));
        };
        live.state.turn = Some(input.turn);
        let ensure = EnsureThread {
            thread: self.thread,
            model: input.model.clone(),
            permission_mode: input.permission_mode,
            tools: live.tools.clone(),
            resume: native.clone(),
        };
        let bound = match self
            .on_session("ensure_thread", call, interrupts, |s| {
                s.ensure_thread(ensure)
            })
            .await
        {
            Step::Done(Ok(bound)) => bound,
            Step::Done(Err(e)) => return Step::Done(Err(e)),
            Step::Cut(next) => return Step::Cut(next),
        };
        if native.as_ref() != Some(&bound) {
            let (recorded, ack) = oneshot::channel();
            let report = Report::Bound {
                profile: profile.clone(),
                native: bound,
                recorded,
            };
            if let Some(cut) = self.report_and_wait(report, ack, interrupts).await {
                return cut;
            }
        }
        // The prompt as the person wrote it is what the log keeps. What the
        // bot adds to it is the bot's own.
        let sent = steps::prompt_sent(&whose, &input);
        let turn = input.turn;
        let shaped = tokio::select! {
            biased;
            next = interrupts.recv() => return Step::Cut(next),
            shaped = bots::shape(&self.shared, role, &whose, input) => shaped,
        };
        if let Some(fault) = shaped.fault {
            let _ = self.actor.send(Report::MemoryMissing(fault)).await;
        }
        if let Some(priming) = shaped.priming {
            let (recorded, ack) = oneshot::channel();
            let report = Report::Primed {
                turn,
                priming,
                recorded,
            };
            if let Some(cut) = self.report_and_wait(report, ack, interrupts).await {
                return cut;
            }
        }
        // The wait for the model begins as the prompt goes out, so the
        // harness's first events, which flow while this call is in
        // flight, end it.
        if let Some(live) = self.session.as_mut() {
            live.state.wait.prompted(turn);
        }
        let started = self
            .on_session("start_turn", call, interrupts, |s| {
                s.start_turn(shaped.input)
            })
            .await;
        if matches!(started, Step::Done(Ok(()))) {
            self.shared.steps.record(sent);
        } else if let Some(live) = self.session.as_mut() {
            live.state.wait.stop(WaitEnd::StartFailed);
        }
        started
    }

    /// Tells the actor a fact to record and waits until it has, so the
    /// fact precedes what the runner does next. The actor drops the
    /// acknowledgement unsent when it cannot record the fact, and closes its
    /// mailbox when it stops. `Some` says the wait ended without the fact
    /// recorded: an interrupt arrived (`Cut(Some)`), or the actor is gone
    /// (`Cut(None)`).
    async fn report_and_wait(
        &self,
        report: Report,
        ack: oneshot::Receiver<()>,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
    ) -> Option<Step<()>> {
        if self.actor.send(report).await.is_err() {
            return Some(Step::Cut(None));
        }
        tokio::select! {
            biased;
            next = interrupts.recv() => Some(Step::Cut(next)),
            acked = ack => acked.is_err().then_some(Step::Cut(None)),
            () = self.actor.closed() => Some(Step::Cut(None)),
        }
    }

    /// Where and how the thread's sessions run. The folder is its
    /// project's root, or the engine's workdir for a thread whose project
    /// the log does not hold. A thread of the `asks` project runs in a
    /// folder of its own, made when its first session opens. A root that is
    /// not a folder on this machine fails the open. Only a project the user
    /// trusted is trusted: a thread with no project and an ask are not.
    async fn place(&self) -> Result<Place, String> {
        let thread = self.thread;
        let (project, tools, bot) = self
            .shared
            .store
            .run(move |s| {
                s.read(|r| {
                    let Some(view) = r.thread(thread)? else {
                        return Ok((None, Tools::all(), false));
                    };
                    let project: ProjectStream = r.load(view.project)?;
                    let project = project
                        .project()
                        .map(|p| (PathBuf::from(p.root()), p.is_trusted()));
                    Ok((project, view.tools, view.bot.is_some()))
                })
            })
            .await
            .map_err(|_| "the store stopped".to_owned())?
            .map_err(|e| format!("reading the thread's project: {e}"))?;
        let (cwd, trusted) = match project {
            None => (self.shared.workdir.clone(), false),
            Some((root, _)) if root == self.shared.asks => {
                let own = root.join(thread.to_string());
                std::fs::create_dir_all(&own)
                    .map_err(|e| format!("making the ask's folder {}: {e}", own.display()))?;
                (own, false)
            }
            Some((root, trusted)) if root.is_dir() => (root, trusted),
            Some((root, _)) => {
                return Err(format!(
                    "the project folder {} is not a folder on this machine",
                    root.display()
                ));
            }
        };
        Ok(Place {
            cwd,
            tools,
            trusted,
            bot,
        })
    }

    async fn open(&mut self, profile: &ProfileId, whose: &Whose) -> Result<(), String> {
        let driver = self
            .shared
            .drivers
            .get(profile)
            .ok_or_else(|| format!("no profile `{}`", profile.0))?;
        // The place first: a turn that cannot open closes no other
        // thread's idle session for nothing.
        let Place {
            cwd,
            tools,
            trusted,
            bot,
        } = self.place().await?;
        if (bot || whose.bot().is_some()) && !driver.accepts_bot_sessions() {
            return Err(format!(
                "profile `{}` only accepts plain sessions",
                profile.0
            ));
        }
        let slot = self.shared.sessions.acquire(profile).await;
        // A bot's thread may call the agent tool endpoint, with a token of
        // its own that works for as long as this session is open.
        let grant = (bot && !driver.requires_direct_owner() && self.shared.tool_endpoint.is_some())
            .then(|| self.shared.tokens.grant(self.thread));
        let tools_endpoint =
            self.shared
                .tool_endpoint
                .clone()
                .zip(grant.as_ref())
                .map(|(url, grant)| ToolEndpoint {
                    url,
                    token: grant.token().to_owned(),
                });
        let started = steps::session_opened(whose, profile, &cwd);
        let decl = whose.bot().and_then(|bot| self.shared.bots.decl(bot));
        let skill = if driver.requires_owner_worker_approval() {
            owner::worker_skill()
        } else if driver.requires_direct_owner() && (bot || whose.bot().is_some()) {
            let bot = decl
                .as_ref()
                .ok_or("missing bot declaration for owner chat")?;
            owner::chat_skill(bot)
        } else {
            crate::skill::botd(decl.as_ref(), whose.is_worker())
        };
        let open = driver.open_session(OpenSession {
            skills: vec![skill],
            cwd,
            trusted,
            thread: self.thread,
            tools: tools_endpoint,
        });
        let session = within(self.shared.timeouts.call, "open_session", open).await?;
        self.shared.steps.record(started);
        self.session = Some(Live {
            profile: profile.clone(),
            whose: whose.clone(),
            tools,
            trusted,
            grant,
            runtime: session.runtime,
            events: session.events,
            state: SessionState {
                coordinator: (driver.requires_direct_owner()
                    && driver.answers_owner_tasks()
                    && driver.coordinates_owner_tasks()
                    && bot)
                    .then(|| owner::Coordinator::new(&self.shared, self.thread)),
                turn: None,
                broken: false,
                ended: false,
                idle_since: Instant::now(),
                wait: ModelWait::new(self.shared.steps.clone(), whose.clone()),
                slot,
            },
        });
        Ok(())
    }

    async fn answer(
        &mut self,
        effect: Effect,
        turn: TurnId,
        request: RequestId,
        answer: RequestAnswer,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
    ) {
        let runs = self
            .session
            .as_ref()
            .is_some_and(|live| live.state.turn == Some(turn));
        if !runs {
            self.report(effect, Done::Answered(Answered::NoSession))
                .await;
            return;
        }
        let thread = self.thread;
        // The wait for the model begins as the answer goes out, for the
        // reason the prompt's does: the harness's next events flow while
        // this call is in flight.
        if let Some(live) = self.session.as_mut() {
            live.state.wait.answered();
        }
        let step = self
            .on_session("answer", self.shared.timeouts.call, interrupts, |s| {
                s.answer(thread, request, answer)
            })
            .await;
        let (outcome, next) = match step {
            Step::Done(Ok(())) => (Answered::Delivered, None),
            Step::Done(Err(e)) => (Answered::Refused(e), None),
            Step::Cut(next) => {
                let by = if next.is_some() {
                    "interrupted before the harness took it"
                } else {
                    "the session closed before the harness took it"
                };
                (Answered::Refused(by.to_owned()), next)
            }
        };
        if matches!(outcome, Answered::Refused(_)) {
            if let Some(live) = self.session.as_mut() {
                live.state.wait.stop(WaitEnd::AnswerRefused);
            }
            self.end_turn(turn).await;
        }
        self.report(effect, Done::Answered(outcome)).await;
        if let Some(interrupt) = next {
            self.interrupt(interrupt, interrupts).await;
        }
    }

    /// Asks the harness to stop the turn. Any failure, not only a timeout,
    /// closes the session, which ends the turn. A harness that declares no
    /// interrupt is not asked: its session is closed. A turn no session runs has
    /// either ended or not started; one that has not is never started. A
    /// further interrupt, or the runner stopping, cuts the call short and
    /// closes the session.
    async fn interrupt(
        &mut self,
        first: Interrupt,
        interrupts: &mut mpsc::UnboundedReceiver<Interrupt>,
    ) {
        let mut next = Some(first);
        while let Some(Interrupt { effect, turn }) = next.take() {
            if !self.harness_interrupts() {
                // Closing drops the turn's end. One the harness already
                // reported is passed on first, so it stands.
                self.forward_reported().await;
            }
            let runs = self
                .session
                .as_ref()
                .is_some_and(|live| live.state.turn == Some(turn));
            if runs && !self.harness_interrupts() {
                // The harness reports a turn it was not asked to stop as
                // failed when its process goes. The user asked for this
                // end, so that report is dropped and the session's end
                // settles the turn.
                self.ending = Some(turn);
                self.close().await;
                self.ending = None;
            } else if runs {
                let thread = self.thread;
                let timeouts = self.shared.timeouts;
                let step = self
                    .on_session(
                        "interrupt",
                        timeouts.interrupt + timeouts.call,
                        interrupts,
                        |s| s.interrupt(thread, turn, timeouts.interrupt),
                    )
                    .await;
                match step {
                    Step::Done(Ok(())) => {}
                    Step::Done(Err(reason)) => {
                        tracing::warn!(
                            thread = %self.thread,
                            turn = %turn,
                            %reason,
                            "the interrupt failed; closing the session"
                        );
                        self.close().await;
                    }
                    Step::Cut(cut) => {
                        self.close().await;
                        next = cut;
                    }
                }
            } else {
                self.interrupted = Some(turn);
            }
            self.report(effect, Done::Interrupted).await;
        }
    }

    /// Passes on the events the session has reported and the runner has not
    /// yet read.
    async fn forward_reported(&mut self) {
        if let Some(live) = self.session.as_mut() {
            while let Ok(event) = live.events.try_recv() {
                forward(&self.actor, &mut live.state, event).await;
            }
        }
    }

    /// Whether the live session's harness declares that it stops a turn on
    /// request.
    fn harness_interrupts(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|live| self.shared.drivers.get(&live.profile))
            .is_some_and(|driver| driver.capabilities().has(Feature::Interrupt))
    }

    /// Closes the session, if there is one, forwarding the events it still
    /// produces, and reports its end. The only way a session ends.
    ///
    /// A turn's end reported during the close is passed on once the session
    /// is dropped, which terminates its process group: a turn settles only
    /// once its harness is gone. The end of the turn being ended
    /// ([`Self::end_turn`]) is dropped.
    async fn close(&mut self) {
        let Some(live) = self.session.take() else {
            return;
        };
        let Live {
            profile,
            whose,
            runtime,
            mut events,
            mut state,
            grant,
            ..
        } = live;
        // The session is closing, so its token stops working before its
        // process is gone.
        drop(grant);
        let limit = self.shared.timeouts.call;
        let mut held = Vec::new();
        let mut closing = Box::pin(tokio::time::timeout(limit, runtime.close()));
        let closed = loop {
            tokio::select! {
                biased;
                event = events.recv(), if !state.ended => match event {
                    Some(event) => self.pass_closing(&mut state, &mut held, event).await,
                    None => state.ended = true,
                },
                closed = &mut closing => break closed.is_ok(),
            }
        };
        drop(closing);
        if !closed {
            tracing::warn!(
                thread = %self.thread,
                ?limit,
                "the harness session did not close in time; dropping it"
            );
        }
        while let Ok(event) = events.try_recv() {
            self.pass_closing(&mut state, &mut held, event).await;
        }
        // Dropping a session terminates its process group.
        drop(runtime);
        for event in held {
            forward(&self.actor, &mut state, event).await;
        }
        state.wait.stop(WaitEnd::SessionClosed);
        self.shared
            .steps
            .record(steps::session_closed(&whose, &profile, state.turn, closed));
        let _ = self
            .actor
            .send(Report::Ended {
                left_open: state.turn,
            })
            .await;
    }

    /// Passes on an event of a closing session, holding back a turn's end
    /// until the session is dropped (see [`Runner::close`]).
    async fn pass_closing(
        &self,
        state: &mut SessionState,
        held: &mut Vec<HarnessEvent>,
        event: HarnessEvent,
    ) {
        match &event {
            HarnessEvent::CapabilitiesObserved { .. } => {}
            HarnessEvent::TurnEnded { turn, .. } if Some(*turn) == self.ending => {}
            HarnessEvent::TurnEnded { .. } => held.push(event),
            _ => forward(&self.actor, state, event).await,
        }
    }
}

/// Passes an event to the actor, noting a turn its harness ended. Waits
/// for room: a busy actor slows the harness's reader.
async fn forward(actor: &mpsc::Sender<Report>, state: &mut SessionState, event: HarnessEvent) {
    // Session reports are ordered, but a peer can send late events.
    // Do not pass evidence across a turn or session boundary.
    if let HarnessEvent::CapabilitiesObserved { turn, .. } = &event
        && (state.turn != Some(*turn) || state.ended || state.broken)
    {
        return;
    }
    if !state.broken
        && !state.ended
        && let Some(turn) = state.turn
        && let Some(controller) = state.coordinator.as_mut()
    {
        controller.observe(turn, &event).await;
    }
    state.wait.on_event(&event);
    if let HarnessEvent::TurnEnded {
        turn, disposition, ..
    } = &event
    {
        if state.turn == Some(*turn) {
            state.turn = None;
            state.idle_since = Instant::now();
            state.slot.idle(state.idle_since);
        }
        state.broken |= *disposition == ThreadDisposition::Broken;
    }
    let _ = actor.send(Report::Event(event)).await;
}

async fn next_event(live: Option<&mut Live>) -> Option<HarnessEvent> {
    match live {
        Some(live) if !live.state.ended => live.events.recv().await,
        _ => std::future::pending().await,
    }
}

async fn or_pending(future: Option<impl Future<Output = ()>>) {
    match future {
        Some(future) => future.await,
        None => std::future::pending().await,
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Runs a harness call against its deadline.
async fn within<T>(
    limit: Duration,
    call: &str,
    future: impl Future<Output = Result<T, HarnessError>>,
) -> Result<T, String> {
    match tokio::time::timeout(limit, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(format!("{call}: {e}")),
        Err(_) => Err(format!(
            "the harness did not answer {call} within {limit:?}"
        )),
    }
}
