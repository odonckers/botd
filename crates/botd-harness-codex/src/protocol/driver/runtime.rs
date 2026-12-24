//! botd opens a session for each thread. A single worker owns this profile's
//! App Server and sends events to the session that owns each thread.
use super::{Profile, Restricted, Result, invalid};
use botd_harness::{
    BoxFuture, EnsureThread, ForkThread, HarnessDriver, HarnessError, HarnessEvent, HarnessSession,
    OpenSession, Probe, RollbackTarget, SESSION_EVENT_BUFFER, Session, SteerInput, TurnInput,
    domain::{
        Enforcement, Feature, HarnessCapabilities, ModelSelection, NativeThreadRef, PermissionMode,
        ProfileId, RequestAnswer, RequestId, Steering, ThreadId, ThreadsPerSession, TurnId,
    },
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, mpsc, oneshot};

type Events = mpsc::Sender<HarnessEvent>;
type Reply<T> = oneshot::Sender<Result<T>>;
type Commands = mpsc::UnboundedSender<Command>;

enum Command {
    Open(ThreadId, Commands, super::OwnerSession, Reply<Session>),
    Ensure(EnsureThread, Reply<NativeThreadRef>),
    Start(TurnInput, Reply<()>),
    Interrupt(ThreadId, TurnId, Duration, Reply<()>),
    Answer(ThreadId, RequestId, RequestAnswer, Reply<()>),
    #[cfg(all(test, target_os = "macos"))]
    Stop(oneshot::Sender<()>),
    Close(ThreadId, oneshot::Sender<()>),
}

struct Runtime {
    thread: ThreadId,
    commands: Commands,
    closed: AtomicBool,
}

impl Runtime {
    fn close_once(&self) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        if !self.closed.swap(true, Ordering::AcqRel) {
            let _ = self.commands.send(Command::Close(self.thread, tx));
        }
        rx
    }

    async fn call<T>(&self, thread: ThreadId, make: impl FnOnce(Reply<T>) -> Command) -> Result<T> {
        if thread != self.thread || self.closed.load(Ordering::Acquire) {
            return Err(HarnessError::SessionStopped);
        }
        let (tx, rx) = oneshot::channel();
        self.commands
            .send(make(tx))
            .map_err(|_| HarnessError::SessionStopped)?;
        rx.await.unwrap_or(Err(HarnessError::SessionStopped))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        drop(self.close_once());
    }
}

impl HarnessSession for Runtime {
    fn ensure_thread(&self, r: EnsureThread) -> BoxFuture<'_, Result<NativeThreadRef>> {
        Box::pin(self.call(r.thread, move |tx| Command::Ensure(r, tx)))
    }
    fn start_turn(&self, r: TurnInput) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.call(r.thread, move |tx| Command::Start(r, tx)))
    }
    fn interrupt(&self, id: ThreadId, turn: TurnId, limit: Duration) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.call(id, move |tx| Command::Interrupt(id, turn, limit, tx)))
    }
    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _ = self.close_once().await;
        })
    }
    fn steer(&self, _: SteerInput) -> BoxFuture<'_, Result<()>> {
        unsupported()
    }
    fn apply_model(&self, _: ThreadId, _: ModelSelection) -> BoxFuture<'_, Result<()>> {
        unsupported()
    }
    fn rollback(&self, _: ThreadId, _: RollbackTarget) -> BoxFuture<'_, Result<()>> {
        unsupported()
    }
    fn compact(&self, _: ThreadId) -> BoxFuture<'_, Result<()>> {
        unsupported()
    }
    fn fork(&self, _: ForkThread) -> BoxFuture<'_, Result<NativeThreadRef>> {
        unsupported()
    }
    fn answer(
        &self,
        thread: ThreadId,
        id: RequestId,
        answer: RequestAnswer,
    ) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.call(thread, move |tx| Command::Answer(thread, id, answer, tx)))
    }
}

fn unsupported<T: 'static>() -> BoxFuture<'static, Result<T>> {
    Box::pin(async { Err(HarnessError::Unsupported) })
}

pub(super) struct Driver {
    id: ProfileId,
    restriction: Arc<Restricted>,
    capabilities: HarnessCapabilities,
    commands: Mutex<Option<Commands>>,
}

impl Driver {
    #[cfg(all(test, target_os = "macos"))]
    pub(super) async fn stop_fixture(&self) {
        let (tx, rx) = oneshot::channel();
        assert!(
            self.commands
                .lock()
                .await
                .as_ref()
                .unwrap()
                .send(Command::Stop(tx))
                .is_ok()
        );
        rx.await.unwrap();
    }

    pub(super) fn new(id: ProfileId, restriction: Arc<Restricted>) -> Self {
        let single = restriction.single_thread();
        #[cfg(feature = "local-codex")]
        let reviews_source = restriction.account.file_policy().is_some();
        #[cfg(not(feature = "local-codex"))]
        let reviews_source = false;
        let mut features = std::collections::BTreeSet::from([Feature::Interrupt]);
        if !restriction.account.ephemeral() {
            features.insert(Feature::Resume);
        }
        Self {
            id,
            restriction,
            commands: Mutex::new(None),
            capabilities: HarnessCapabilities {
                permission_modes: [PermissionMode::ApprovalRequired].into(),
                enforcement: if reviews_source {
                    Enforcement::ClientBoundary
                } else {
                    Enforcement::Native
                },
                threads_per_session: if single {
                    ThreadsPerSession::One
                } else {
                    ThreadsPerSession::Many
                },
                features,
                steering: Steering::None,
            },
        }
    }
}

impl HarnessDriver for Driver {
    fn profile(&self) -> &ProfileId {
        &self.id
    }
    fn capabilities(&self) -> &HarnessCapabilities {
        &self.capabilities
    }
    fn accepts_bot_sessions(&self) -> bool {
        #[cfg(feature = "local-codex")]
        if matches!(
            self.restriction.account,
            super::AccountMode::Local {
                mode: super::local::LocalProfile::Chat,
                ..
            }
        ) {
            return true;
        }
        self.answers_owner_tasks()
            || self.requires_owner_worker_approval()
            || !self.restriction.account.signed_in()
    }
    fn answers_owner_tasks(&self) -> bool {
        #[cfg(feature = "local-codex")]
        if matches!(
            self.restriction.account,
            super::AccountMode::Local {
                mode: super::local::LocalProfile::Task | super::local::LocalProfile::Coordinator,
                ..
            }
        ) {
            return true;
        }
        false
    }
    fn coordinates_owner_tasks(&self) -> bool {
        #[cfg(feature = "local-codex")]
        if matches!(
            self.restriction.account,
            super::AccountMode::Local {
                mode: super::local::LocalProfile::Coordinator,
                ..
            }
        ) {
            return true;
        }
        false
    }
    fn requires_owner_worker_approval(&self) -> bool {
        self.restriction.account.worker_only()
    }
    fn requires_direct_owner(&self) -> bool {
        self.restriction.account.signed_in()
    }
    fn probe(&self) -> BoxFuture<'_, Probe> {
        Box::pin(async move {
            let lock = self.commands.lock().await;
            if lock.as_ref().is_none_or(Commands::is_closed) {
                match Profile::launch(self.restriction.clone()).await {
                    Ok(mut p) => p.retire().await,
                    Err(HarnessError::SignInRequired) => {
                        return Probe::SignInRequired {
                            version: "0.179.0".into(),
                        };
                    }
                    Err(_) => return Probe::NotInstalled,
                }
            }
            Probe::Ready {
                version: "0.179.0".into(),
            }
        })
    }
    fn open_session(&self, r: OpenSession) -> BoxFuture<'_, Result<Session>> {
        Box::pin(async move {
            if r.tools.is_some()
                || (matches!(self.restriction.account, super::AccountMode::Owner(..))
                    && (r.cwd.to_str() != Some(self.restriction.home()) || r.trusted))
                || !super::known(self.restriction.account.model())
            {
                return Err(HarnessError::Unsupported);
            }
            let skill = if self.restriction.account.signed_in() {
                super::owner::instructions(&r.skills)?
            } else {
                None
            };
            let owner = super::OwnerSession {
                #[cfg(feature = "local-codex")]
                selected_model: None,
                skill,
                #[cfg(feature = "local-codex")]
                project: if let Some(policy) = self.restriction.account.file_policy() {
                    if !r.trusted {
                        return Err(HarnessError::Unsupported);
                    }
                    Some(
                        super::project::Project::open(&r.cwd, policy)
                            .map_err(|_| HarnessError::Unsupported)?,
                    )
                } else {
                    None
                },
            };
            let mut pool = self.commands.lock().await;
            let commands = if let Some(sender) = pool.as_ref().filter(|s| !s.is_closed()) {
                sender.clone()
            } else {
                let profile = Profile::launch(self.restriction.clone()).await?;
                // The engine allows one pending call per thread. Drop must
                // always be able to enqueue Close without an await.
                let (tx, rx) = mpsc::unbounded_channel();
                tokio::spawn(run(profile, rx));
                *pool = Some(tx.clone());
                tx
            };
            let (tx, rx) = oneshot::channel();
            commands
                .send(Command::Open(r.thread, commands.clone(), owner, tx))
                .map_err(|_| HarnessError::SessionStopped)?;
            rx.await.map_err(|_| HarnessError::SessionStopped)?
        })
    }
}

fn check(model: &ModelSelection, mode: PermissionMode) -> Result<()> {
    if !super::known(&model.model.0)
        || !model.options.is_empty()
        || mode != PermissionMode::ApprovalRequired
    {
        return Err(HarnessError::Unsupported);
    }
    Ok(())
}

impl Profile {
    fn native(&self, id: ThreadId) -> Option<String> {
        self.routes
            .threads
            .iter()
            .find(|(_, t)| t.id == id)
            .map(|(name, _)| name.clone())
    }
    async fn stop_thread(&mut self, id: ThreadId) -> Result<()> {
        let Some(native) = self.native(id) else {
            return Ok(());
        };
        if let Some(turn) = self.routes.threads[&native].running {
            self.interrupt(&native, turn, Duration::from_secs(5))
                .await?;
        }
        self.routes.threads.remove(&native);
        Ok(())
    }
    async fn ensure(&mut self, r: EnsureThread) -> Result<NativeThreadRef> {
        check(&r.model, r.permission_mode)?;
        let valid_tools = if self.restriction.account.worker_only() {
            r.tools.iter().next().is_none()
        } else {
            r.tools.is_all()
        };
        if !valid_tools {
            return Err(HarnessError::Unsupported);
        }
        // Local workers own exactly one session. Bind its model before issuing
        // any thread RPC, including a resume. Probes keep their fixed model.
        #[cfg(feature = "local-codex")]
        if matches!(self.restriction.account, super::AccountMode::Local { .. })
            && self.routes.owner.selected_model.is_none()
        {
            self.routes.owner.selected_model = Some(r.model.model.clone());
        }
        if self.model() != r.model.model.0 {
            return Err(HarnessError::Unsupported);
        }
        #[cfg(feature = "local-codex")]
        if self.restriction.account.retains_history() {
            return self
                .ensure_history(r.thread, r.resume, self.native(r.thread))
                .await;
        }
        if let Some(native) = self.native(r.thread) {
            if r.resume.as_ref().is_some_and(|old| old.0 != native) {
                return Err(invalid());
            }
            return Ok(NativeThreadRef(native));
        }
        match r.resume {
            // A second turn on the same live thread can name the native ID.
            // Never restore an ephemeral thread into a new process.
            Some(_) if self.restriction.account.ephemeral() => Err(HarnessError::Unsupported),
            Some(resume) => self.resume(r.thread, &resume.0).await.map(NativeThreadRef),
            None => self
                .create(r.thread, self.restriction.account.ephemeral())
                .await
                .map(NativeThreadRef),
        }
    }
    async fn turn(&mut self, r: TurnInput) -> Result<()> {
        check(&r.model, r.permission_mode)?;
        if self.model() != r.model.model.0 || !r.message.attachments.is_empty() {
            return Err(HarnessError::Unsupported);
        }
        let native = self.native(r.thread).ok_or_else(invalid)?;
        self.restriction.account.reserve(&r.message.text)?;
        self.start(&native, r.turn, &r.message.text).await
    }
}

async fn deliver(sessions: &HashMap<ThreadId, Events>, event: HarnessEvent) {
    let id = match &event {
        HarnessEvent::TurnStarted { thread, .. }
        | HarnessEvent::TurnEnded { thread, .. }
        | HarnessEvent::RequestOpened { thread, .. }
        | HarnessEvent::RequestWithdrawn { thread, .. }
        | HarnessEvent::Item { thread, .. } => *thread,
        HarnessEvent::Delta(delta) => delta.thread,
        _ => return,
    };
    if let Some(sink) = sessions.get(&id) {
        let _ = sink.send(event).await;
    }
}

// Keep the conservative refusal for a cancellation, a second choice for
// one request, or an uncertain queue. Distinct pending command reviews may
// proceed in order. Each still goes through the normal live checks at send.
fn independent_answers(
    profile: &Profile,
    current: ThreadId,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    queued: &mut VecDeque<Command>,
) -> bool {
    let waiting = commands.len();
    if waiting == 0 && queued.is_empty() {
        return true;
    }
    if profile.pending.is_some() || waiting > SESSION_EVENT_BUFFER.saturating_sub(queued.len()) {
        return false;
    }
    for _ in 0..waiting {
        let Ok(next) = commands.try_recv() else {
            return false;
        };
        queued.push_back(next);
    }
    let mut seen = HashSet::from([current]);
    queued.iter().all(|command| {
        matches!(command,
            Command::Answer(thread, id, RequestAnswer::Choose { option }, tx)
                if !tx.is_closed()
                    && matches!(option.as_str(), "accept" | "decline")
                    && seen.insert(*thread)
                    && profile.routes.commands.awaiting(*thread, *id)
        )
    }) && commands.is_empty()
}

async fn run(mut profile: Profile, mut commands: mpsc::UnboundedReceiver<Command>) {
    let mut sessions = HashMap::<ThreadId, Events>::new();
    let mut queued = VecDeque::new();
    loop {
        while let Some(event) = profile.routes.events.pop_front() {
            deliver(&sessions, event).await;
        }
        let command = tokio::select! {
            biased;
            event=profile.next()=>match event{
                Ok(e)=>{deliver(&sessions,e).await;continue;},
                Err(_)=>break
            },
            command = async {
                match queued.pop_front() {
                    Some(next) => Some(next),
                    None => commands.recv().await,
                }
            } => match command { Some(command) => command, None => break },
        };
        match command {
            Command::Open(id, sender, owner, reply) => {
                if profile.restriction.single_thread() && !sessions.is_empty() {
                    let _ = reply.send(Err(HarnessError::ThreadInUse));
                } else if let std::collections::hash_map::Entry::Vacant(slot) = sessions.entry(id) {
                    let (sink, events) = mpsc::channel(SESSION_EVENT_BUFFER);
                    slot.insert(sink);
                    profile.routes.owner = owner;
                    let runtime = Box::new(Runtime {
                        thread: id,
                        commands: sender,
                        closed: AtomicBool::new(false),
                    });
                    // A cancelled opener drops the session and enqueues Close.
                    let _ = reply.send(Ok(Session { runtime, events }));
                } else {
                    let _ = reply.send(Err(HarnessError::ThreadInUse));
                }
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::Stop(tx) => {
                profile.transport.stop_fixture();
                let _ = tx.send(());
            }
            Command::Answer(thread, id, answer, tx) => {
                // A queued cancellation or conflicting answer must never turn
                // an earlier refusal into a grant.
                if tx.is_closed()
                    || !independent_answers(&profile, thread, &mut commands, &mut queued)
                {
                    if profile.pending.is_some() || profile.routes.commands.awaiting(thread, id) {
                        profile.retire().await;
                    }
                    let _ = tx.send(Err(invalid()));
                } else {
                    let result = profile.answer(thread, id, answer).await;
                    let _ = tx.send(result);
                }
            }
            Command::Ensure(r, tx) => {
                if tx.is_closed() {
                    continue;
                }
                let _ = tx.send(profile.ensure(r).await);
            }
            Command::Start(r, tx) => {
                if tx.is_closed() {
                    continue;
                }
                let _ = tx.send(profile.turn(r).await);
            }
            Command::Interrupt(thread, turn, limit, tx) => {
                let result = match profile.native(thread) {
                    Some(native) => profile.interrupt(&native, turn, limit).await,
                    None => Err(invalid()),
                };
                let _ = tx.send(result);
            }
            Command::Close(id, ack) => {
                // Keep siblings alive only after a confirmed stop. A failed
                // interrupt leaves the shared server unsafe to reuse.
                let retire = sessions.len() == 1 || profile.stop_thread(id).await.is_err();
                if retire {
                    profile.retire().await;
                    commands.close();
                }
                // The interrupt may have read events for either session.
                // Deliver them in order before dropping the closing sender.
                while let Some(event) = profile.routes.events.pop_front() {
                    deliver(&sessions, event).await;
                }
                sessions.remove(&id);
                let _ = ack.send(());
                if retire {
                    return;
                }
            }
        }
        if sessions.is_empty() {
            break;
        }
    }
    profile.retire().await;
}

#[cfg(test)]
mod tests;
