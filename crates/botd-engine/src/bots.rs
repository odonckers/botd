//! Bots in the engine: which bots are declared, the standing thread of each,
//! and what a bot's turn adds to the prompt it starts with.
//!
//! A bot is a file the user owns, so the server hands the engine the bots it
//! loaded ([`Engine::set_bots`]) at start and whenever the files change. The
//! engine keeps what a file cannot: the bot's stream, with its identity and
//! its one standing thread, and the thread itself. Setting the bots again
//! only does what is missing, so it converges after a crash or a reload.
//!
//! Each turn of a bot's standing thread starts with the bot's soul, then its
//! instructions, then the memory server's priming, then the event. The turn
//! is recorded in the bot's memory afterwards, as a pending effect.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use botd_config::bots::{Soul, SoulSource};
use botd_domain::{
    BotEngineCommand, BotId, BotName, BotStream, CommandId, EngineCommand, ItemContent,
    ModelSelection, PermissionMode, ProjectCommand, ProjectId, ProjectStream, ProviderContent,
    ProviderInstanceId, Thread, ThreadCommand, ThreadId, ThreadRole, ThreadStream, Tools, TurnId,
    UserMessage,
};
use botd_memory::{Budget, EventKind, PrimeAnswer, PrimeEvent, PrimeRequest, Remember};
use botd_provider::TurnInput;
use botd_store::{BotOfThread, Outcome};
use serde_json::json;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::actor::Msg;
use crate::{Engine, EngineError, Shared, effects};

/// How long a turn waits for its priming. Past it the turn starts without
/// memory and the bot is told so: memory never holds a turn up.
pub(crate) const PRIMING_DEADLINE: Duration = Duration::from_secs(3);

/// How long a failed `remember` waits before the next try.
pub(crate) const REMEMBER_RETRY: Duration = Duration::from_secs(60);

/// The most characters the memory protocol takes as an event.
const EVENT_LIMIT: usize = 20_000;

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
}

impl BotDecl {
    /// A bot's id: the one its file declares, or one made from its name, so
    /// the same file always names the same bot.
    pub fn id_for(name: &BotName, declared: Option<Uuid>) -> BotId {
        declared.map_or_else(
            || BotId::from_uuid(Uuid::new_v5(&NAMESPACE, name.as_str().as_bytes())),
            BotId::from_uuid,
        )
    }
}

/// The declared bots and the threads they stand in.
#[derive(Default)]
pub(crate) struct Registry {
    decls: BTreeMap<BotId, BotDecl>,
    standing: HashMap<ThreadId, BotId>,
}

impl Registry {
    pub(crate) fn new(bots: &[BotDecl]) -> Self {
        Self {
            decls: bots.iter().map(|b| (b.id, b.clone())).collect(),
            standing: HashMap::new(),
        }
    }

    pub(crate) fn of_thread(&self, thread: ThreadId) -> Option<&BotDecl> {
        self.decls.get(self.standing.get(&thread)?)
    }
}

/// What the activity log asks of the registry: the bot a thread stands in.
pub(crate) fn bot_of_thread(registry: &Arc<Mutex<Registry>>) -> BotOfThread {
    let registry = Arc::clone(registry);
    Arc::new(move |thread| {
        let registry = registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        registry
            .of_thread(thread)
            .map(|d| d.name.as_str().to_owned())
    })
}

/// What priming gave a turn, kept until the turn is remembered.
#[derive(Clone, Debug)]
pub(crate) struct Primed {
    pub(crate) decision_id: String,
    pub(crate) refs: Vec<String>,
}

pub(crate) type Primings = HashMap<(ThreadId, TurnId), Primed>;

/// A turn to record in a bot's memory.
pub(crate) struct RememberJob {
    pub(crate) bot: BotName,
    pub(crate) memory: Remember,
}

impl Shared {
    /// Notes that `thread` is the standing thread of `bot`, as its stream
    /// says.
    pub(crate) fn note_standing(&self, thread: ThreadId, bot: BotId) {
        self.bots().standing.insert(thread, bot);
    }

    pub(crate) fn bot_decl_of(&self, thread: ThreadId) -> Option<BotDecl> {
        self.bots().of_thread(thread).cloned()
    }

    fn bots(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.bots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn primings(&self) -> std::sync::MutexGuard<'_, Primings> {
        self.primings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn forget_priming(&self, thread: ThreadId, turn: TurnId) {
        self.primings().remove(&(thread, turn));
    }
}

impl Engine {
    /// Makes these the bots, and sees that each has what it needs: a stream
    /// that knows its name, a home project and its standing thread. A bot
    /// that is no longer declared is removed, and keeps its history.
    ///
    /// `unusable` names the bots whose files exist but could not be used, so
    /// a typo in a file never removes its bot: it keeps what it had.
    ///
    /// It does only what is missing, so it is safe to call again with the
    /// same bots, and after a crash it finishes what the crash cut short.
    /// A bot that cannot be set up is reported in the result and the others
    /// still are.
    pub async fn set_bots(
        &self,
        bots: Vec<BotDecl>,
        unusable: &[BotName],
    ) -> Vec<(BotName, EngineError)> {
        self.shared.bots().decls = bots.iter().map(|b| (b.id, b.clone())).collect();
        let mut failed = Vec::new();
        for bot in &bots {
            if let Err(e) = self.ensure_bot(bot).await {
                tracing::error!(bot = %bot.name, error = %e, "a bot could not be set up");
                failed.push((bot.name.clone(), e));
            }
        }
        if let Err(e) = self.remove_missing(&bots, unusable).await {
            tracing::error!(error = %e, "bots no longer declared could not be removed");
        }
        failed
    }

    /// Removes every stored bot that no file declares any longer.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method path is not general over the reader's lifetime"
    )]
    async fn remove_missing(
        &self,
        bots: &[BotDecl],
        unusable: &[BotName],
    ) -> Result<(), EngineError> {
        let stored = self
            .shared
            .store
            .run(|s| s.read(|r| r.bots()))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        for stored in stored.iter().filter(|b| !b.removed) {
            let kept = bots.iter().any(|b| b.id == stored.id)
                || unusable.iter().any(|n| n.as_str() == stored.name);
            if !kept {
                self.remove_bot(stored.id).await?;
            }
        }
        Ok(())
    }

    async fn ensure_bot(&self, bot: &BotDecl) -> Result<(), EngineError> {
        let home = bot.home.clone();
        tokio::task::spawn_blocking(move || private_dir(&home))
            .await
            .map_err(|e| EngineError::Ledger(std::io::Error::other(e)))?
            .map_err(EngineError::Ledger)?;
        let project = self.ensure_home_project(bot).await?;
        let state = self.load_bot(bot.id).await?;
        if state
            .bot()
            .is_none_or(|b| b.name() != &bot.name || b.is_removed())
        {
            self.dispatch_bot(
                bot.id,
                BotEngineCommand::Register {
                    name: bot.name.clone(),
                },
            )
            .await?;
        }
        let state = self.load_bot(bot.id).await?;
        let known = state.bot();
        let current = known
            .and_then(|b| b.standing())
            .filter(|s| s.provider == bot.provider)
            .map(|s| s.thread);
        let thread = current
            .unwrap_or_else(|| standing_id(bot.id, known.map_or(0, botd_domain::Bot::generation)));
        // The thread is created under an id derived from the bot and the
        // thread, so a crash between the steps repeats them harmlessly.
        let created = self
            .create_on_actor(
                thread,
                effects::derived_in("standing", thread.as_uuid(), bot.id.as_uuid()),
                EngineCommand::CreateWithRole {
                    project,
                    title: bot.name.as_str().to_owned(),
                    provider: bot.provider.clone(),
                    model: bot.model.clone(),
                    permission_mode: bot.permission_mode,
                    tools: Tools::all(),
                    role: ThreadRole::Standing { bot: bot.id },
                },
            )
            .await?;
        if let Outcome::Rejected(rejection) = created {
            return Err(EngineError::Refused(format!(
                "the standing thread of {} was refused: {rejection}",
                bot.name
            )));
        }
        if current.is_none() {
            let before = known.and_then(|b| b.standing()).map(|s| s.thread);
            self.dispatch_bot(
                bot.id,
                BotEngineCommand::OpenStanding {
                    thread,
                    provider: bot.provider.clone(),
                },
            )
            .await?;
            if let Some(old) = before {
                self.archive(old).await?;
            }
        } else {
            self.sync_settings(bot, thread).await?;
        }
        self.shared.note_standing(thread, bot.id);
        Ok(())
    }

    /// Brings the thread's model and permission mode in line with the file,
    /// from the next turn.
    async fn sync_settings(&self, bot: &BotDecl, thread: ThreadId) -> Result<(), EngineError> {
        let state: ThreadStream = self
            .shared
            .store
            .run(move |s| s.read(|r| r.load(thread)))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)?;
        let Some(current) = state.thread() else {
            return Ok(());
        };
        if current.model() != &bot.model {
            self.dispatch(
                thread,
                fresh_id(),
                ThreadCommand::SetModel {
                    model: bot.model.clone(),
                },
            )
            .await?;
        }
        if current.permission_mode() != bot.permission_mode {
            self.dispatch(
                thread,
                fresh_id(),
                ThreadCommand::SetPermissionMode {
                    mode: bot.permission_mode,
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn archive(&self, thread: ThreadId) -> Result<(), EngineError> {
        self.dispatch(
            thread,
            fresh_id(),
            ThreadCommand::SetArchived { archived: true },
        )
        .await
        .map(drop)
    }

    async fn remove_bot(&self, id: BotId) -> Result<(), EngineError> {
        let state = self.load_bot(id).await?;
        if state.bot().is_some_and(|b| !b.is_removed()) {
            self.dispatch_bot(id, BotEngineCommand::Remove).await?;
        }
        Ok(())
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
        if let Some(command) = command {
            crate::project::dispatch(&self.shared, project, fresh_id(), command).await?;
        }
        Ok(project)
    }

    async fn load_bot(&self, id: BotId) -> Result<BotStream, EngineError> {
        self.shared
            .store
            .run(move |s| s.read(|r| r.load(id)))
            .await
            .map_err(|_| EngineError::Unavailable)?
            .map_err(EngineError::Store)
    }

    /// Decides and commits a fact on the bot's stream. Like a project, the
    /// stream has no actor: the store's thread is its one writer.
    async fn dispatch_bot(
        &self,
        bot: BotId,
        command: BotEngineCommand,
    ) -> Result<Outcome, EngineError> {
        crate::bot_stream::dispatch(&self.shared, bot, fresh_id(), command).await
    }

    /// Creates a thread through its actor, the one writer of its stream.
    async fn create_on_actor(
        &self,
        thread: ThreadId,
        id: CommandId,
        command: EngineCommand,
    ) -> Result<Outcome, EngineError> {
        let (reply, rx) = oneshot::channel();
        self.shared.send(thread, Msg::Engine { id, command, reply });
        rx.await.map_err(|_| EngineError::Unavailable)?
    }
}

fn fresh_id() -> CommandId {
    CommandId::from_uuid(Uuid::now_v7())
}

/// The standing thread a bot opens as its `generation`th, which the same bot
/// and generation always give.
fn standing_id(bot: BotId, generation: u32) -> ThreadId {
    let mut name = bot.as_uuid().as_bytes().to_vec();
    name.extend_from_slice(b"standing");
    name.extend_from_slice(&generation.to_be_bytes());
    ThreadId::from_uuid(Uuid::new_v5(&NAMESPACE, &name))
}

/// Makes the folder if it is not there, readable by its owner only.
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// The prompt a bot's turn starts with, and what priming gave it.
///
/// A thread that is not a bot's standing thread gets its input back.
pub(crate) async fn shape(shared: &Shared, mut input: TurnInput) -> TurnInput {
    let thread = input.thread;
    let Some(bot) = shared.bot_decl_of(thread) else {
        return input;
    };
    let soul = {
        let source = bot.soul.clone();
        tokio::task::spawn_blocking(move || source.read())
            .await
            .unwrap_or(Soul::None)
    };
    if let Soul::Refused(reason) = &soul {
        tracing::warn!(bot = %bot.name, %reason, "a turn runs with no soul");
        shared.steps.record(
            botd_store::NewStep::point(botd_domain::StepKind::BotSoulRefused, reason.clone())
                .on_thread(thread)
                .in_turn(input.turn)
                .for_bot(bot.name.as_str()),
        );
    }
    let (primed, missing) = match &shared.memory {
        Err(_) => (None, false),
        Ok(memory) => {
            let request = PrimeRequest {
                channel_id: None,
                event: PrimeEvent {
                    text: clip(&input.message.text),
                    kind: EventKind::Message,
                    subject_ids: Vec::new(),
                },
                budget: Budget::default(),
                standing_hash: None,
            };
            match tokio::time::timeout(PRIMING_DEADLINE, memory.prime(&bot.name, &request)).await {
                Ok(Ok(answer)) => (Some(answer), false),
                Ok(Err(e)) => {
                    tracing::warn!(bot = %bot.name, error = %e, "a turn runs without priming");
                    (None, true)
                }
                Err(_) => {
                    tracing::warn!(bot = %bot.name, "priming took too long; the turn runs without it");
                    (None, true)
                }
            }
        }
    };
    if let Some(answer) = &primed {
        shared.primings().insert(
            (thread, input.turn),
            Primed {
                decision_id: answer.decision_id.clone(),
                refs: refs_of(answer),
            },
        );
    }
    input.message.text = compose(&Parts {
        soul: match &soul {
            Soul::Text(text) => Some(text),
            Soul::None | Soul::Refused(_) => None,
        },
        soul_problem: match &soul {
            Soul::Refused(reason) => Some(reason),
            _ => None,
        },
        instructions: &bot.instructions,
        priming: primed.as_ref(),
        memory_missing: missing,
        event: &input.message.text,
    });
    input
}

fn clip(text: &str) -> String {
    text.chars().take(EVENT_LIMIT).collect()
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

pub(crate) struct Parts<'a> {
    pub(crate) soul: Option<&'a str>,
    pub(crate) soul_problem: Option<&'a str>,
    pub(crate) instructions: &'a str,
    pub(crate) priming: Option<&'a PrimeAnswer>,
    pub(crate) memory_missing: bool,
    pub(crate) event: &'a str,
}

/// The soul, then the instructions, then memory as it came, then the event.
pub(crate) fn compose(parts: &Parts<'_>) -> String {
    let mut prompt = String::new();
    if let Some(soul) = parts.soul {
        prompt.push_str("# Your soul\n\n");
        prompt.push_str(soul.trim_end());
        prompt.push_str("\n\n");
    }
    prompt.push_str("# Your instructions\n\n");
    prompt.push_str(parts.instructions.trim_end());
    prompt.push_str("\n\n");
    if let Some(problem) = parts.soul_problem {
        let _ = write!(
            prompt,
            "Note: your soul could not be used, so this turn has none: {problem}.\n\n"
        );
    }
    if let Some(answer) = parts.priming {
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
    if parts.memory_missing {
        prompt.push_str("Note: your memory could not be reached for this turn.\n\n");
    }
    prompt.push_str("# Event\n\n");
    prompt.push_str(parts.event);
    prompt
}

/// The memory to record for `turn` of a bot's thread, or `None` when there
/// is nothing to record: no memory server, or no reply.
pub(crate) fn remember_job(
    shared: &Shared,
    thread: ThreadId,
    state: &Thread,
    turn: TurnId,
) -> Option<RememberJob> {
    let bot = shared.bot_decl_of(thread)?;
    shared.memory.as_ref().ok()?;
    let event = state.item(state.turn(turn)?.prompt())?;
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
    let primed = shared.primings().get(&(thread, turn)).cloned();
    let cited = cited(&reply, primed.as_ref());
    let payload = match &primed {
        Some(p) => json!({ "prime": p.decision_id, "cited": cited }),
        None => json!({ "cited": cited }),
    };
    Some(RememberJob {
        memory: Remember {
            content: format!("Event: {event}\n\nReply: {reply}"),
            kind: "episode".to_owned(),
            channel_id: None,
            subject_ids: Vec::new(),
            valid_to: None,
            source_type: Some("conversation".to_owned()),
            payload: Some(payload),
        },
        bot: bot.name,
    })
}

/// The refs a reply names on its `Memories used:` line, as far as the
/// priming offered them.
fn cited(reply: &str, primed: Option<&Primed>) -> Vec<String> {
    let mut refs: Vec<String> = Vec::new();
    for line in reply.lines() {
        let Some((_, rest)) = line.split_once("Memories used:") else {
            continue;
        };
        for word in rest.split(|c: char| c.is_whitespace() || c == ',') {
            let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if !word.is_empty()
                && primed.is_none_or(|p| p.refs.iter().any(|r| r == word))
                && !refs.iter().any(|r| r == word)
            {
                refs.push(word.to_owned());
            }
        }
    }
    refs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_cites_only_refs_the_priming_offered() {
        let primed = Primed {
            decision_id: "d".to_owned(),
            refs: vec!["0193a1b2".to_owned()],
        };
        let reply = "Done. Memories used: 0193a1b2, deadbeef";
        assert_eq!(cited(reply, Some(&primed)), ["0193a1b2"]);
        assert_eq!(cited(reply, None), ["0193a1b2", "deadbeef"]);
        assert_eq!(cited("No citation.", Some(&primed)), Vec::<String>::new());
    }

    #[test]
    fn a_standing_thread_id_is_stable_and_differs_by_generation() {
        let bot = BotId::from_u128(1);
        assert_eq!(standing_id(bot, 0), standing_id(bot, 0));
        assert_ne!(standing_id(bot, 0), standing_id(bot, 1));
        assert_ne!(standing_id(bot, 0), standing_id(BotId::from_u128(2), 0));
    }

    #[test]
    fn a_bot_without_a_declared_id_gets_one_from_its_name() {
        let name = BotName::new("scout").unwrap();
        assert_eq!(BotDecl::id_for(&name, None), BotDecl::id_for(&name, None));
        let declared = Uuid::from_u128(9);
        assert_eq!(BotDecl::id_for(&name, Some(declared)).as_uuid(), declared);
    }
}
