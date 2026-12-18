//! Bots in the engine: which bots are declared, how each is set up, and what
//! a bot's turn adds to the prompt it starts with.
//!
//! A bot is a file the user owns, so the server hands the engine the bots it
//! loaded ([`Engine::start`]) and whenever the files change
//! ([`Engine::set_bots`]). The engine keeps what a file cannot: the bot's
//! stream, with its identity and its one standing thread, and the thread
//! itself. Declaring a bot again only does what is missing, so it converges
//! after a crash or a reload.
//!
//! Each turn of a bot's standing thread starts with the bot's soul, then its
//! instructions, then the memory server's priming, then the event. The turn
//! is recorded in the bot's memory afterwards, as a pending effect.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use botd_config::bots::{Soul, SoulSource};
use botd_config::schema::Access;
use botd_domain::{
    BotEngineCommand, BotId, BotName, BotStream, CommandId, EngineCommand, InboxSource,
    ItemContent, MemoryRefusal, ModelSelection, PermissionMode, Priming, ProjectCommand, ProjectId,
    ProjectStream, ProviderContent, ProviderInstanceId, StepKind, TEXT_LIMIT, Task, TaskPhase,
    Thread, ThreadCommand, ThreadId, ThreadOrigin, ThreadRole, ThreadSpec, Tools, TurnId,
    TurnOutcome, UserMessage,
};
use botd_memory::{Budget, EventKind, PrimeAnswer, PrimeEvent, PrimeRequest, Remember};
use botd_provider::TurnInput;
use botd_store::{NewStep, Outcome};
use serde_json::json;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::actor::Msg;
use crate::steps::Whose;
use crate::{Engine, EngineError, Shared, effects, stream};

/// How long a turn waits for its priming. Past it the turn starts without
/// memory and the bot is told so: memory never holds a turn up.
pub(crate) const PRIMING_DEADLINE: Duration = Duration::from_secs(3);

/// How long a failed `remember` waits before the next try.
pub(crate) const REMEMBER_RETRY: Duration = Duration::from_secs(60);

/// The most characters the memory protocol takes as the text of an event or
/// the content of a memory.
const MEMORY_LIMIT: usize = 20_000;

/// The most of a memory's content its event may take, so a long message
/// leaves room for the reply that answers it.
const EVENT_SHARE: usize = 4_000;

/// The most characters of a worker's last message that go to the bot that
/// started it.
const RESULT_LIMIT: usize = 6_000;

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d62_6f74_7300_0000_0000_0001);

/// A bot as its file declares it, with every default filled in.
#[derive(Clone, Debug)]
pub struct BotDecl {
    pub id: BotId,
    pub name: BotName,
    pub description: String,
    pub instructions: String,
    /// The provider instance, model and permission mode the standing
    /// thread's turns use. Changing the instance replaces the thread.
    pub provider: ProviderInstanceId,
    pub model: ModelSelection,
    pub permission_mode: PermissionMode,
    pub soul: SoulSource,
    /// The bot's working directory, which its threads run in.
    pub home: PathBuf,
    /// What the bot's file lets it do beyond its own tasks, with the steps
    /// `[threads]` holds for approval added to its `ask_before`.
    pub access: Access,
}

/// `[bots] max_hops` until the server says otherwise, which is its default.
const DEFAULT_MAX_HOPS: u32 = 6;

/// The bots the server loaded: the ones whose files declare them, and the
/// names of the files that exist but could not be used.
#[derive(Clone, Debug, Default)]
pub struct Bots {
    pub declared: Vec<BotDecl>,
    /// A bot of one of these names keeps the declaration it had and is never
    /// removed: a typo in a file must not cost the bot its soul, its
    /// instructions or its memory.
    pub broken: Vec<BotName>,
}

/// A bot that could not be set up, and why. The others still were.
#[derive(Debug)]
pub struct BotFailure {
    pub bot: BotName,
    pub error: EngineError,
}

/// The declared bots, by id.
pub(crate) struct Registry {
    decls: Mutex<BTreeMap<BotId, BotDecl>>,
    max_hops: AtomicU32,
    /// Where the bot files are, so a bot can write another.
    bots_dir: Mutex<Option<PathBuf>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            decls: Mutex::default(),
            max_hops: AtomicU32::new(DEFAULT_MAX_HOPS),
            bots_dir: Mutex::new(None),
        }
    }
}

impl Registry {
    pub(crate) fn new(bots: Option<&Bots>) -> Self {
        let registry = Self::default();
        if let Some(bots) = bots {
            registry.replace(bots);
        }
        registry
    }

    /// Makes `bots.declared` the declarations. A bot named in
    /// `bots.broken` that is not declared keeps the one it had.
    pub(crate) fn replace(&self, bots: &Bots) {
        let mut decls = self.decls.lock().unwrap_or_else(PoisonError::into_inner);
        let kept: Vec<BotDecl> = decls
            .values()
            .filter(|d| {
                bots.broken.contains(&d.name) && !bots.declared.iter().any(|b| b.id == d.id)
            })
            .cloned()
            .collect();
        *decls = bots
            .declared
            .iter()
            .cloned()
            .chain(kept)
            .map(|d| (d.id, d))
            .collect();
    }

    pub(crate) fn decl(&self, bot: BotId) -> Option<BotDecl> {
        self.decls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&bot)
            .cloned()
    }

    /// Every declared bot, by id.
    pub(crate) fn all(&self) -> Vec<BotDecl> {
        self.decls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    pub(crate) fn bots_dir(&self) -> Option<PathBuf> {
        self.bots_dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn max_hops(&self) -> u32 {
        self.max_hops.load(Ordering::Relaxed)
    }

    pub(crate) fn id_of(&self, name: &BotName) -> Option<BotId> {
        self.decls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .find(|d| &d.name == name)
            .map(|d| d.id)
    }
}

impl Engine {
    /// Tells the engine where the bot files are, so that `create_bot` can
    /// write one. Without it no bot can.
    pub fn set_bots_dir(&self, dir: PathBuf) {
        *self
            .shared
            .bots
            .bots_dir
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(dir);
    }

    /// Sets how many bot-to-bot steps one action may cause, from `[bots]
    /// max_hops`. It applies to the next step a bot takes.
    pub fn set_max_hops(&self, max_hops: u32) {
        self.shared.bots.max_hops.store(max_hops, Ordering::Relaxed);
    }

    /// Makes these the bots, and sees that each has what it needs: a stream
    /// that knows its name, a home project and its standing thread. A bot
    /// that is no longer declared is removed, and keeps its history.
    /// [`Engine::start`] does this for the bots in its config, so the server
    /// calls it only when the files change.
    ///
    /// It does only what is missing, so it is safe to call again with the
    /// same bots, and after a crash it finishes what the crash cut short.
    /// A bot that cannot be set up is logged here, once, and returned; the
    /// others still are set up.
    pub async fn set_bots(&self, bots: Bots) -> Vec<BotFailure> {
        self.shared.bots.replace(&bots);
        let mut failed = Vec::new();
        for bot in &bots.declared {
            if let Err(error) = self.declare(bot).await {
                tracing::error!(bot = %bot.name, %error, "a bot could not be set up");
                failed.push(BotFailure {
                    bot: bot.name.clone(),
                    error,
                });
            }
        }
        if let Err(error) = self.remove_missing(&bots).await {
            tracing::error!(%error, "bots no longer declared could not be removed");
        }
        failed
    }

    /// Removes every stored bot that no file declares any longer, and that
    /// no unusable file stands for.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method path is not general over the reader's lifetime"
    )]
    async fn remove_missing(&self, bots: &Bots) -> Result<(), EngineError> {
        let stored = self
            .shared
            .store
            .run(|s| s.read(|r| r.bots()))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        for stored in stored.iter().filter(|b| !b.removed) {
            let kept = bots.declared.iter().any(|b| b.id == stored.id)
                || bots.broken.iter().any(|n| n.as_str() == stored.name);
            if !kept {
                self.dispatch_bot(stored.id, BotEngineCommand::Remove)
                    .await?;
            }
        }
        Ok(())
    }

    /// Sees that the bot is registered under its name and description, and
    /// has a standing thread on its provider instance, made as its file says.
    async fn declare(&self, bot: &BotDecl) -> Result<(), EngineError> {
        let home = bot.home.clone();
        tokio::task::spawn_blocking(move || private_dir(&home))
            .await
            .map_err(|e| EngineError::Ledger(std::io::Error::other(e)))?
            .map_err(EngineError::Ledger)?;
        let project = self.ensure_home_project(bot).await?;
        let before = self.standing_of(bot.id).await?;
        self.dispatch_bot(
            bot.id,
            BotEngineCommand::Declare {
                name: bot.name.clone(),
                description: bot.description.clone(),
                standing: ThreadId::from_uuid(Uuid::now_v7()),
                spec: ThreadSpec {
                    project,
                    title: bot.name.as_str().to_owned(),
                    provider: bot.provider.clone(),
                    model: bot.model.clone(),
                    permission_mode: bot.permission_mode,
                    tools: Tools::all(),
                    origin: ThreadOrigin::default(),
                },
            },
        )
        .await?;
        let after = self.standing_of(bot.id).await?;
        if after == before {
            return match after {
                Some(thread) => self.sync_settings(bot, thread).await,
                None => Ok(()),
            };
        }
        // The new standing thread is created, and the one it replaced
        // archived, by the effects the declaration owes. Their threads carry
        // them out now rather than when they next start.
        for thread in [after, before].into_iter().flatten() {
            self.resume(thread).await?;
        }
        Ok(())
    }

    /// Has the thread's actor carry out the effects its stream owes, and
    /// waits until it has.
    async fn resume(&self, thread: ThreadId) -> Result<(), EngineError> {
        let (done, rx) = oneshot::channel();
        self.shared.send(thread, Msg::Resume { done });
        rx.await.map_err(|_| EngineError::Unavailable)?
    }

    /// The bot's standing thread, if it has one.
    async fn standing_of(&self, bot: BotId) -> Result<Option<ThreadId>, EngineError> {
        let state: BotStream = self
            .shared
            .store
            .run(move |s| s.read(|r| r.load(bot)))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        Ok(state.bot().and_then(|b| b.standing()).map(|s| s.thread))
    }

    /// Brings the thread's model and permission mode in line with the file,
    /// from the next turn.
    async fn sync_settings(&self, bot: &BotDecl, thread: ThreadId) -> Result<(), EngineError> {
        let state: botd_domain::ThreadStream = self
            .shared
            .store
            .run(move |s| s.read(|r| r.load(thread)))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        let Some(current) = state.thread() else {
            // Declared, and its creation is still owed: a crash left it.
            return self.resume(thread).await;
        };
        if current.model() != &bot.model {
            let model = bot.model.clone();
            self.change(bot, thread, ThreadCommand::SetModel { model })
                .await?;
        }
        if current.permission_mode() != bot.permission_mode {
            let mode = bot.permission_mode;
            self.change(bot, thread, ThreadCommand::SetPermissionMode { mode })
                .await?;
        }
        Ok(())
    }

    async fn change(
        &self,
        bot: &BotDecl,
        thread: ThreadId,
        command: ThreadCommand,
    ) -> Result<(), EngineError> {
        match self.dispatch(thread, fresh_id(), command).await? {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => Err(EngineError::Refused(format!(
                "the standing thread of {} refused its new settings: {rejection}",
                bot.name
            ))),
        }
    }

    /// The bot's home as a project, named for the bot.
    async fn ensure_home_project(&self, bot: &BotDecl) -> Result<ProjectId, EngineError> {
        let project = ProjectId::from_uuid(Uuid::new_v5(
            &NAMESPACE,
            [bot.id.as_uuid().as_bytes().as_slice(), b"home"]
                .concat()
                .as_slice(),
        ));
        let state: ProjectStream = self
            .shared
            .store
            .run(move |s| s.read(|r| r.load(project)))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        let command = match state.project() {
            None => Some(ProjectCommand::Create {
                title: bot.name.as_str().to_owned(),
                root: bot.home.to_string_lossy().into_owned(),
            }),
            Some(p) if p.title() != bot.name.as_str() => Some(ProjectCommand::Rename {
                title: bot.name.as_str().to_owned(),
            }),
            Some(_) => None,
        };
        let Some(command) = command else {
            return Ok(project);
        };
        let outcome = self.project_fact(project, fresh_id(), command).await?;
        match outcome {
            Outcome::Accepted { .. } => Ok(project),
            Outcome::Rejected(rejection) => Err(EngineError::Refused(format!(
                "the home project of {} was refused: {rejection}",
                bot.name
            ))),
        }
    }

    /// Decides and commits a fact on the bot's stream, with the effects it
    /// owes. A refusal is an error: a bot's own facts are the engine's to
    /// get right.
    async fn dispatch_bot(&self, bot: BotId, command: BotEngineCommand) -> Result<(), EngineError> {
        match stream::bot_fact(&self.shared, bot, fresh_id(), move |s| s.decide(&command)).await? {
            Outcome::Accepted { .. } => Ok(()),
            Outcome::Rejected(rejection) => Err(EngineError::Refused(format!(
                "the bot's stream refused a fact: {rejection}"
            ))),
        }
    }
}

pub(crate) fn fresh_id() -> CommandId {
    CommandId::from_uuid(Uuid::now_v7())
}

/// Makes the folder if it is not there, readable by its owner only.
#[cfg(unix)]
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Makes the folder if it is not there.
#[cfg(not(unix))]
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// The commands that create the thread `thread` as the bot's stream says it
/// is made, or `None` when the stream says no such thread.
///
/// A standing thread is made with what its bot has open to read: a task that
/// was filed and not yet read is put in its inbox, and when work was already
/// under way the thread is told it was restarted. A worker is made with the
/// message it starts from.
pub(crate) fn creation(state: &BotStream, thread: ThreadId) -> Option<Vec<EngineCommand>> {
    let bot = state.bot()?;
    if let Some(standing) = bot.standing().filter(|s| s.thread == thread) {
        let mut commands = vec![EngineCommand::CreateForBot {
            spec: standing.spec.clone(),
            role: ThreadRole::Standing { bot: bot.id() },
            first: None,
        }];
        commands.extend(
            bot.open_tasks()
                .filter(|t| t.phase() == TaskPhase::Queued)
                .map(|t| task_item(thread, t)),
        );
        // A thought the bot did not file is the new thread's to read.
        commands.extend(
            bot.unfiled_captures()
                .into_iter()
                .map(|c| crate::captures::capture_item(thread, bot, c)),
        );
        let working: Vec<&Task> = bot
            .open_tasks()
            .filter(|t| t.phase() == TaskPhase::Working)
            .collect();
        if !working.is_empty() {
            commands.push(EngineCommand::QueueInbox {
                item: effects::inbox_id(thread, "restart", bot.id().as_uuid()),
                source: InboxSource::Restart,
                text: restart_text(&working),
            });
        }
        return Some(commands);
    }
    let (task, worker) = bot.worker(thread)?;
    // A task that ended let go of the message its workers start from, and a
    // worker that was never made has nothing left to be made for.
    let first = worker.first.clone()?;
    Some(vec![EngineCommand::CreateForBot {
        spec: worker.spec.clone(),
        role: ThreadRole::Worker {
            bot: bot.id(),
            task: task.id(),
            parent: worker.parent,
        },
        first: Some(first),
    }])
}

/// The command that puts a task in `thread`'s inbox, read as the task it is.
pub(crate) fn task_item(thread: ThreadId, task: &Task) -> EngineCommand {
    EngineCommand::QueueInbox {
        item: effects::inbox_id(thread, "task", task.id().as_uuid()),
        source: InboxSource::Task { task: task.id() },
        text: task_text(task),
    }
}

/// What a bot reads when it is handed a task.
fn task_text(task: &Task) -> String {
    format!(
        "New task {id}: {title}\n\n{brief}\n\n\
         This task is yours. Start worker threads for it with start_worker (task \"{id}\"), \
         split it with create_subtask, report your progress with report_task, and report it \
         done or failed when it is over. A task is done only when its subtasks are.",
        id = task.id(),
        title = task.title(),
        brief = task.brief(),
    )
}

/// What a bot reads when its standing thread was replaced while it had work
/// under way. It lists the tasks while they fit in what an inbox item may
/// hold, and says how many it left out.
fn restart_text(working: &[&Task]) -> String {
    let opening = "Your thread was restarted, so you have not seen what came before. \
                   These tasks are still yours and still open:\n";
    let closing = "\n\nReport on each, and carry on.";
    // What is left for the list after the lines around it, and the one that
    // says how many tasks it leaves out.
    let room = TEXT_LIMIT - opening.len() - closing.len() - 100;
    let mut list = String::new();
    let mut listed = 0;
    for task in working {
        let mut line = format!("\n- {}: {}", task.id(), task.title());
        if let Some(doing) = task.doing() {
            let _ = write!(line, " (last reported: {doing})");
        }
        if list.len() + line.len() > room {
            break;
        }
        list.push_str(&line);
        listed += 1;
    }
    let mut text = format!("{opening}{list}");
    if listed < working.len() {
        let _ = write!(
            text,
            "\n\n{} more are open; `bot tasks` lists them.",
            working.len() - listed
        );
    }
    text.push_str(closing);
    text
}

/// What a bot reads when a worker's turn ends: what the worker said last, or
/// why it did not finish.
pub(crate) fn result_text(worker: &Thread, turn: TurnId) -> String {
    let said = worker
        .items()
        .iter()
        .rev()
        .filter(|i| i.turn() == turn)
        .find_map(|i| match i.content() {
            ItemContent::Provider(ProviderContent::AssistantMessage { text }) => {
                Some(text.as_str())
            }
            _ => None,
        });
    let outcome = match worker.turn(turn).and_then(botd_domain::Turn::outcome) {
        Some(TurnOutcome::Failed { message }) => format!("failed: {message}"),
        Some(TurnOutcome::Interrupted) => "was interrupted".to_owned(),
        Some(TurnOutcome::Completed) | None => "finished".to_owned(),
    };
    let mut text = format!(
        "Worker thread {} (\"{}\") {outcome} its turn.",
        worker.id(),
        worker.title(),
    );
    match said {
        Some(said) => {
            let _ = write!(text, "\n\n{}", clip(said, RESULT_LIMIT));
        }
        None => text.push_str("\n\nIt said nothing."),
    }
    text
}

/// What the memory server gave a turn: nothing was asked, an answer, or
/// no answer.
pub(crate) enum Memory {
    /// The bot has no memory, or the turn has no text to prime with.
    Off,
    Primed(Box<PrimeAnswer>),
    /// The turn runs without its memory. The fault is the server's, and the
    /// person is to be told, unless the server only did not answer in time
    /// or answered a refusal that is not about the bot's credentials.
    Missing(Option<MemoryFault>),
}

/// How the memory server failed a bot, in a way a person can mend.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum MemoryFault {
    /// The server could not be reached, or failed.
    Unreachable,
    /// The server answered and refused the bot's credentials. The message is
    /// the server's own sentence.
    Credentials(String),
}

/// The most characters of the server's sentence the person is shown.
const FAULT_SHOWN: usize = 200;

impl MemoryFault {
    /// The fault a failed call shows. `None` for a server that answered and
    /// refused for another reason, or does not offer the call: it is not
    /// down, and sending the call again cannot mend it.
    pub(crate) fn of(error: &botd_memory::Error) -> Option<Self> {
        match error {
            botd_memory::Error::Unavailable(_) => Some(Self::Unreachable),
            botd_memory::Error::Refused {
                code: MemoryRefusal::Unauthorized | MemoryRefusal::Forbidden,
                message,
            } => Some(Self::Credentials(clip(message, FAULT_SHOWN))),
            botd_memory::Error::Refused { .. } | botd_memory::Error::Unsupported { .. } => None,
        }
    }

    /// What the item in the decision queue says.
    pub(crate) fn sentence(&self) -> String {
        match self {
            Self::Unreachable => "The memory server could not be reached, so this bot ran a turn \
                 without its memory. This goes when the server answers again."
                .to_owned(),
            Self::Credentials(why) => format!(
                "The memory server refused this bot's credentials ({why}), so this bot ran a turn \
                 without its memory. Give the bot a token the server accepts. This goes when the \
                 server answers again."
            ),
        }
    }
}

impl Memory {
    fn priming(&self) -> Option<Priming> {
        match self {
            Self::Primed(answer) => Some(Priming {
                decision_id: answer.decision_id.clone(),
                refs: refs_of(answer),
            }),
            Self::Off | Self::Missing(_) => None,
        }
    }
}

/// A bot's turn as it goes to the provider, and what priming gave it.
pub(crate) struct Shaped {
    pub(crate) input: TurnInput,
    pub(crate) priming: Option<Priming>,
    /// Why the memory server failed the bot, when it did and the person is
    /// to be told.
    pub(crate) fault: Option<MemoryFault>,
}

/// The prompt a bot's turn starts with, and what priming gave it.
///
/// Only the standing thread of a bot is shaped: a thread of any other role
/// gets its input back, as does a standing thread whose bot has no
/// declaration (its file never loaded since the server started).
pub(crate) async fn shape(
    shared: &Shared,
    role: ThreadRole,
    whose: Whose,
    mut input: TurnInput,
) -> Shaped {
    let ThreadRole::Standing { bot } = role else {
        return Shaped {
            input,
            priming: None,
            fault: None,
        };
    };
    let Some(bot) = shared.bots.decl(bot) else {
        tracing::warn!(thread = %input.thread, "a bot's turn runs without its declaration: its file has not loaded");
        return Shaped {
            input,
            priming: None,
            fault: None,
        };
    };
    let (soul, memory) = gather(shared, whose, &bot, &input).await;
    input.message.text = compose(&Parts {
        soul: &soul,
        instructions: &bot.instructions,
        memory: &memory,
        event: &input.message.text,
    });
    Shaped {
        input,
        priming: memory.priming(),
        fault: match memory {
            Memory::Missing(fault) => fault,
            Memory::Off | Memory::Primed(_) => None,
        },
    }
}

/// Reads the bot's soul and asks its memory server to prime the turn.
async fn gather(shared: &Shared, whose: Whose, bot: &BotDecl, input: &TurnInput) -> (Soul, Memory) {
    let source = bot.soul.clone();
    let soul = tokio::task::spawn_blocking(move || source.read())
        .await
        .unwrap_or(Soul::None);
    if let Soul::Refused(reason) = &soul {
        tracing::warn!(bot = %bot.name, %reason, "a turn runs with no soul");
        shared.steps.record(
            whose.attach(
                NewStep::point(StepKind::BotSoulRefused, reason.clone()).in_turn(input.turn),
            ),
        );
    }
    let text = &input.message.text;
    let memory = match &shared.memory {
        // An event of no text cannot be primed, and is no failure.
        Err(_) => Memory::Off,
        Ok(_) if text.trim().is_empty() => Memory::Off,
        Ok(memory) => {
            let request = PrimeRequest {
                channel_id: None,
                event: PrimeEvent {
                    text: clip(text, MEMORY_LIMIT),
                    kind: EventKind::Message,
                    subject_ids: Vec::new(),
                },
                budget: Budget::default(),
                standing_hash: None,
            };
            match tokio::time::timeout(PRIMING_DEADLINE, memory.prime(&bot.name, &request)).await {
                Ok(Ok(answer)) => Memory::Primed(Box::new(answer)),
                Ok(Err(e)) => {
                    tracing::warn!(bot = %bot.name, error = %e, "a turn runs without priming");
                    Memory::Missing(MemoryFault::of(&e))
                }
                // A server that is slow is not one that is down: the turn goes
                // on without its memory and the person is not told.
                Err(_) => {
                    tracing::warn!(bot = %bot.name, "priming took too long; the turn runs without it");
                    Memory::Missing(None)
                }
            }
        }
    };
    (soul, memory)
}

/// At most `limit` characters of `text`, ending in an ellipsis where it was
/// cut.
pub(crate) fn clip(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut clipped: String = text.chars().take(limit.saturating_sub(1)).collect();
    clipped.push('…');
    clipped
}

fn refs_of(answer: &PrimeAnswer) -> Vec<String> {
    answer
        .standing
        .items
        .iter()
        .chain(&answer.cued.items)
        .chain(&answer.recent.items)
        .map(|i| i.reference.clone())
        .collect()
}

/// What goes into a bot's prompt.
pub(crate) struct Parts<'a> {
    pub(crate) soul: &'a Soul,
    pub(crate) instructions: &'a str,
    pub(crate) memory: &'a Memory,
    pub(crate) event: &'a str,
}

/// The soul, then the instructions, then memory as it came, then the event.
pub(crate) fn compose(parts: &Parts<'_>) -> String {
    let mut prompt = String::new();
    if let Soul::Text(soul) = parts.soul {
        prompt.push_str("# Your soul\n\n");
        prompt.push_str(soul.trim_end());
        prompt.push_str("\n\n");
    }
    prompt.push_str("# Your instructions\n\n");
    prompt.push_str(parts.instructions.trim_end());
    prompt.push_str("\n\n");
    if let Soul::Refused(problem) = parts.soul {
        let _ = write!(
            prompt,
            "Note: your soul could not be used, so this turn has none: {problem}.\n\n"
        );
    }
    match parts.memory {
        Memory::Off => {}
        Memory::Primed(answer) => {
            for text in [
                answer.standing.text.as_deref().unwrap_or_default(),
                &answer.cued.text,
                &answer.recent.text,
            ] {
                if !text.is_empty() {
                    prompt.push_str(text);
                    prompt.push_str("\n\n");
                }
            }
            if !refs_of(answer).is_empty() {
                prompt.push_str(
                    "When your reply rests on a memory above, end it with one line, \
                     `Memories used:` and the ref of each memory it used.\n\n",
                );
            }
        }
        Memory::Missing(_) => {
            prompt.push_str("Note: your memory could not be reached for this turn.\n\n");
        }
    }
    prompt.push_str("# Event\n\n");
    prompt.push_str(parts.event);
    prompt
}

/// A turn to record in a bot's memory.
pub(crate) struct RememberJob {
    pub(crate) bot: BotName,
    pub(crate) memory: Remember,
}

/// The memory to record for `turn` of `bot`'s thread, or `None` when there
/// is nothing to record: the turn has no reply.
pub(crate) fn remember_job(state: &Thread, turn: TurnId, bot: BotName) -> Option<RememberJob> {
    let found = state.turn(turn)?;
    let event = state.item(found.prompt())?;
    let ItemContent::UserMessage(UserMessage { text: event, .. }) = event.content() else {
        return None;
    };
    let reply: Vec<&str> = state
        .items()
        .iter()
        .filter(|i| i.turn() == turn)
        .filter_map(|i| match i.content() {
            ItemContent::Provider(ProviderContent::AssistantMessage { text }) => {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    if reply.is_empty() {
        return None;
    }
    let reply = reply.join("\n\n");
    let priming = found.priming();
    let cited = cited(&reply, priming);
    let payload = match priming {
        Some(p) => json!({ "prime": p.decision_id, "cited": cited }),
        None => json!({ "cited": cited }),
    };
    Some(RememberJob {
        memory: Remember {
            content: episode(event, &reply),
            kind: "episode".to_owned(),
            channel_id: None,
            subject_ids: Vec::new(),
            valid_to: None,
            source_type: Some("conversation".to_owned()),
            payload: Some(payload),
        },
        bot,
    })
}

/// What a turn is remembered as: the event, then the reply, within what the
/// memory protocol takes. The event keeps up to [`EVENT_SHARE`] characters
/// and the reply the rest, so a long event never leaves it none.
fn episode(event: &str, reply: &str) -> String {
    const EVENT: &str = "Event: ";
    const REPLY: &str = "\n\nReply: ";
    let room = MEMORY_LIMIT - EVENT.chars().count() - REPLY.chars().count();
    let event = clip(event, EVENT_SHARE.min(room));
    let reply = clip(reply, room - event.chars().count());
    format!("{EVENT}{event}{REPLY}{reply}")
}

/// The refs a reply names on its `Memories used:` line, among the ones the
/// turn's priming offered. A turn that was not primed offered none, so it
/// cites none.
fn cited(reply: &str, priming: Option<&Priming>) -> Vec<String> {
    let Some(priming) = priming else {
        return Vec::new();
    };
    let mut refs: Vec<String> = Vec::new();
    for line in reply.lines() {
        let Some((_, rest)) = line.split_once("Memories used:") else {
            continue;
        };
        for word in rest.split(|c: char| c.is_whitespace() || c == ',') {
            let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if priming.refs.iter().any(|r| r == word) && !refs.iter().any(|r| r == word) {
                refs.push(word.to_owned());
            }
        }
    }
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn priming(refs: &[&str]) -> Priming {
        Priming {
            decision_id: "d".to_owned(),
            refs: refs.iter().map(|r| (*r).to_owned()).collect(),
        }
    }

    /// A bot with `tasks` working tasks, each titled at the longest, and the
    /// notice its new standing thread reads.
    fn restart_notice(tasks: u128) -> (String, usize) {
        let standing = ThreadId::from_u128(0x77);
        let mut state = BotStream::new(BotId::from_u128(0xb0));
        let declare = BotEngineCommand::Declare {
            name: BotName::new("chief").unwrap(),
            description: String::new(),
            standing,
            spec: ThreadSpec {
                project: ProjectId::from_u128(1),
                title: "chief".to_owned(),
                provider: ProviderInstanceId("fake".to_owned()),
                model: ModelSelection {
                    model: botd_domain::ModelId("m".to_owned()),
                    options: BTreeMap::new(),
                },
                permission_mode: PermissionMode::Auto,
                tools: Tools::all(),
                origin: ThreadOrigin::default(),
            },
        };
        let mut facts = vec![declare];
        for n in 0..tasks {
            let task = botd_domain::TaskId::from_u128(0x1000 + n);
            facts.push(BotEngineCommand::SubmitTask {
                task,
                title: "t".repeat(botd_domain::TITLE_LIMIT),
                brief: "go".to_owned(),
                project: None,
            });
            facts.push(BotEngineCommand::StartTask { task });
        }
        for fact in &facts {
            for event in state.decide(fact).unwrap() {
                state.apply(&event, botd_domain::Timestamp(1)).unwrap();
            }
        }
        let commands = creation(&state, standing).unwrap();
        let text = commands
            .into_iter()
            .find_map(|c| match c {
                EngineCommand::QueueInbox {
                    source: InboxSource::Restart,
                    text,
                    ..
                } => Some(text),
                _ => None,
            })
            .unwrap();
        let listed = text.matches("\n- ").count();
        (text, listed)
    }

    #[test]
    fn a_restart_notice_lists_what_an_inbox_item_holds_and_counts_the_rest() {
        let (all, listed) = restart_notice(3);
        assert_eq!(listed, 3);
        assert!(!all.contains("more are open"), "{all}");

        let (some, listed) = restart_notice(400);
        assert!(listed > 3 && listed < 400, "{listed}");
        assert!(some.chars().count() <= botd_domain::INBOX_LIMIT);
        assert!(
            some.contains(&format!("{} more are open", 400 - listed)),
            "{some}"
        );
        assert!(some.ends_with("Report on each, and carry on."));
    }

    #[test]
    fn a_reply_cites_only_refs_the_priming_offered() {
        let reply = "Done. Memories used: 0193a1b2, deadbeef";
        assert_eq!(cited(reply, Some(&priming(&["0193a1b2"]))), ["0193a1b2"]);
        assert_eq!(
            cited("No citation.", Some(&priming(&["0193a1b2"]))),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_turn_that_was_not_primed_cites_nothing() {
        assert_eq!(
            cited("Done. Memories used: 0193a1b2", None),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_episode_fits_what_the_memory_protocol_takes() {
        let long = "x".repeat(50_000);
        let content = episode(&long, &long);
        assert_eq!(content.chars().count(), MEMORY_LIMIT);
        assert!(content.starts_with("Event: "));
        assert!(content.contains("\n\nReply: "));
        // A short event leaves the reply the rest.
        let short = episode("hi", &long);
        assert_eq!(short.chars().count(), MEMORY_LIMIT);
        // What fits is kept whole.
        assert_eq!(episode("hi", "yo"), "Event: hi\n\nReply: yo");
    }

    #[test]
    fn clipping_counts_characters_not_bytes() {
        let text = "é".repeat(10);
        assert_eq!(clip(&text, 10), text);
        assert_eq!(clip(&text, 4).chars().count(), 4);
        assert!(clip(&text, 4).ends_with('…'));
    }
}
