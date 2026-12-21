//! `create_bot`: a bot writes another bot's file.
//!
//! The agent names values and botd builds the file from them: each value is
//! read by the rule of the config key it goes to, the file is written by the
//! config crate's one writer, checked as the loader will read it and against
//! the maker's access, and published only where no file is. A new bot never
//! outranks its maker: see [`crate::access::Directory::check_access`]. A name is
//! never reused: a bot that was here keeps its history and memory under its
//! name, and a bot written under it would inherit them.

use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use botd_config::BotDocument;
use botd_config::bots::bot_id;
use botd_config::schema::{Access, BotFile};
use botd_config::value::{
    AskStep, ConfigureTarget, CreateBots, ModelRef, Name, Oversee, PermissionMode as FileMode,
    ReportsTo, Sessions, Target,
};
use botd_domain::{BotId, BotName, PermissionMode, TEXT_LIMIT};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::step::{BotStep, Plan};
use super::typed::Typed;
use super::{AgentTool, Caller, ToolError, refuse};
use crate::Engine;

/// What `create_bot` is asked.
#[derive(Serialize, Deserialize, JsonSchema)]
pub(super) struct CreateBot {
    /// The new bot's name: lowercase letters, digits and `-`. It must not be
    /// the name of a bot that exists or ever did, or of a group (`all`,
    /// `team`, ...).
    name: Typed<Name>,
    /// What the bot is always told, ahead of everything else.
    instructions: String,
    /// A line that says what the bot is for.
    description: Option<String>,
    /// `profile/model`. Defaults to the person's default model.
    model: Option<Typed<ModelRef>>,
    /// The bot's permission mode. It may not be wider than yours, and
    /// defaults to yours.
    permission_mode: Option<PermissionMode>,
    /// What the bot may reach. Anything you leave out is the narrowest
    /// there is, and no key may be wider than yours.
    access: Option<NewAccess>,
}

/// The `[access]` of a new bot. Names only: a group would mean other bots
/// for the new bot than for you.
#[derive(Default, Serialize, Deserialize, JsonSchema)]
pub(super) struct NewAccess {
    /// The bot above it: you, or a bot below you. Defaults to you.
    reports_to: Option<Typed<ReportsTo>>,
    /// Bots it may message, by name. Each must be one you may message.
    talk_to: Option<Vec<Typed<Target>>>,
    /// Bots it may hand tasks to, by name. Each must be one you may.
    delegate_to: Option<Vec<Typed<Target>>>,
    /// Whether it may escalate to its manager. Defaults to yours.
    escalate: Option<bool>,
    /// `none`, `reports` or `team`.
    oversee: Option<Typed<Oversee>>,
    /// `no`, `ask` or `yes`.
    create_bots: Option<Typed<CreateBots>>,
    /// Steps that wait for the person. Every step yours holds is added.
    ask_before: Option<Vec<Typed<AskStep>>>,
}

/// A new bot's file, as it is shown to the person and as it will be written.
pub(super) struct NewBot {
    pub(super) name: Name,
    pub(super) path: PathBuf,
    pub(super) text: String,
}

impl Engine {
    /// Plans the writing of a new bot's file, and does it through the one
    /// executor: held for the person when the maker's file says so.
    pub(super) async fn create_bot(
        &self,
        caller: &Caller,
        call: CreateBot,
    ) -> Result<Value, ToolError> {
        let maker = &caller.decl;
        if maker.access.create_bots == CreateBots::No {
            return self.refuse_access(
                caller,
                "You may not write bots: your `create_bots` is `no`. Ask the person to set it to \
                 `ask` or `yes`."
                    .to_owned(),
            );
        }
        let name = call.name.get();
        if ConfigureTarget::reserves(name.as_str()) {
            return refuse(format!(
                "`{}` is a name the access keys read as a group of bots, or the bot itself.",
                name.as_str()
            ));
        }
        let Some(dir) = caller.directory.bots_dir() else {
            return refuse("This server cannot write bot files.");
        };
        self.refuse_if_taken(caller, name, &dir).await?;
        let mode = call.permission_mode.unwrap_or(maker.permission_mode);
        if mode > maker.permission_mode {
            return refuse(format!(
                "You run in {} mode and may not write a bot in the wider {mode} mode.",
                maker.permission_mode
            ));
        }
        let arguments = serde_json::to_value(&call).map_err(|_| ToolError::Unavailable)?;
        let path = dir.join(format!("{}.toml", name.as_str()));
        let text = file_of(caller, &call, mode)?.to_toml(&format!(
            "Written by the bot `{}` with `create_bot`, as `{}`.",
            maker.name.as_str(),
            name.as_str()
        ));
        if text.chars().count() > TEXT_LIMIT {
            return refuse(format!(
                "The file would hold more than {TEXT_LIMIT} characters. Shorten the instructions."
            ));
        }
        // What is checked is what the loader will read back from the text.
        let document = BotDocument::parse(&path, &text).map_err(|diagnostics| {
            ToolError::Refused(format!(
                "The file would not load: {}.",
                diagnostics
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            ))
        })?;
        if let Err(why) = caller
            .directory
            .check_access(maker, None, None, &document.access)
        {
            return self.refuse_access(
                caller,
                format!("A bot you write may not outrank you: {why}."),
            );
        }
        let asked = format!("Write the bot file `{}.toml`:\n\n{text}", name.as_str());
        let name = name.clone();
        self.run_step(
            caller,
            Plan {
                tool: AgentTool::CreateBot,
                arguments,
                task: None,
                asked,
                step: BotStep::CreateBot(NewBot { name, path, text }),
            },
        )
        .await
    }

    /// Refuses a name a bot has, or had: in the files, in the store even
    /// when the bot was removed, by name or by the id the name gives, or with
    /// a soul file waiting under it. A new bot under such a name would be that
    /// bot again, with its memory and its history, or with a soul it never
    /// wrote.
    #[expect(
        clippy::redundant_closure_for_method_calls,
        reason = "the method path is not general over the reader's lifetime"
    )]
    async fn refuse_if_taken(
        &self,
        caller: &Caller,
        name: &Name,
        dir: &Path,
    ) -> Result<(), ToolError> {
        let id = BotId::from_uuid(bot_id(name, None));
        if caller.directory.named(name.as_str()).is_some() || caller.directory.decl(id).is_some() {
            return refuse(format!(
                "A bot called `{}` exists, and `create_bot` never replaces one.",
                name.as_str()
            ));
        }
        let allowed = BotName::new(name.as_str())
            .map_err(|_| ())
            .and_then(|bot| self.shared.identity.bot(&bot).map_err(|_| ()));
        if allowed.is_err() {
            return refuse(format!("`{}` is not a name a bot may have.", name.as_str()));
        }
        let wanted = name.as_str().to_owned();
        let stored = self.read(|r| r.bots()).await?;
        if stored.iter().any(|b| b.id == id || b.name == wanted) {
            return refuse(format!(
                "A bot called `{}` was here, and its history and memory stay with the name, so \
                 `create_bot` never writes a bot under it. Pick another name.",
                name.as_str()
            ));
        }
        let soul = dir.join(format!("{}.soul.md", name.as_str()));
        if blocking(move || Ok(is_there(&soul))).await? {
            return refuse(format!(
                "A soul file for `{}` is in the bots folder, and a new bot would take it as its \
                 own. Pick another name.",
                name.as_str()
            ));
        }
        Ok(())
    }
}

/// The new bot's file, from what the agent asked and what the maker's file
/// allows. Every `[access]` key is written, so none takes a default that is
/// wider than the maker's access.
fn file_of(
    caller: &Caller,
    call: &CreateBot,
    mode: PermissionMode,
) -> Result<BotDocument, ToolError> {
    let maker = &caller.decl;
    let asked = call.access.as_ref();
    let targets = |list: Option<&Vec<Typed<Target>>>| -> Vec<Target> {
        list.map(|items| items.iter().map(|t| t.get().clone()).collect())
            .unwrap_or_default()
    };
    // Every step the maker holds stays held, in the order the maker's file
    // gives them, then what was asked.
    let mut held = maker.access.ask_before.clone();
    for step in asked
        .and_then(|a| a.ask_before.as_ref())
        .into_iter()
        .flatten()
    {
        if !held.contains(step.get()) {
            held.push(*step.get());
        }
    }
    let manager = match asked.and_then(|a| a.reports_to.as_ref()) {
        Some(asked_manager) => asked_manager.get().clone(),
        None => ReportsTo::Bot(Name::new(maker.name.as_str()).map_err(|_| ToolError::Unavailable)?),
    };
    Ok(BotDocument {
        file: BotFile {
            avatar: None,
            avatar_still: None,
            contact: botd_config::value::ContactMode::Private,
            internal_senders: Vec::new(),
            id: None,
            description: call.description.clone().unwrap_or_default(),
            instructions: call.instructions.clone(),
            model: call.model.as_ref().map(|m| m.get().clone()),
            model_options: None,
            permission_mode: Some(file_mode(mode)),
            soul: None,
        },
        access: Access {
            reports_to: manager,
            talk_to: targets(asked.and_then(|a| a.talk_to.as_ref())),
            delegate_to: targets(asked.and_then(|a| a.delegate_to.as_ref())),
            escalate: asked
                .and_then(|a| a.escalate)
                .unwrap_or(maker.access.escalate),
            // A bot made by a bot opens no session.
            sessions: Sessions::None,
            oversee: asked
                .and_then(|a| a.oversee.as_ref())
                .map_or(Oversee::None, |o| *o.get()),
            create_bots: asked
                .and_then(|a| a.create_bots.as_ref())
                .map_or(CreateBots::No, |c| *c.get()),
            ask_before: held,
            // A bot made by a bot opens no session and changes nothing, and
            // asks for its soul to change no sooner than its maker's would.
            configure: Vec::new(),
            soul: maker.access.soul,
        },
    })
}

/// The mode as a bot file writes it.
const fn file_mode(mode: PermissionMode) -> FileMode {
    match mode {
        PermissionMode::ApprovalRequired => FileMode::ApprovalRequired,
        PermissionMode::AutoAcceptEdits => FileMode::AutoAcceptEdits,
        PermissionMode::Auto => FileMode::Auto,
        PermissionMode::FullAccess => FileMode::FullAccess,
    }
}

/// How a step that wrote a file went.
pub(super) enum Written {
    New,
    /// The same file is there: this is the call made again.
    Same,
    Other,
}

/// Writes `text` to `path` if no file is there. The text goes to a file of
/// its own first and is flushed, and the file appears under its name whole
/// and only if the name is free: a loader that looks at the folder at any
/// moment finds no half of a file, and a file that is there is never
/// replaced.
pub(super) async fn write_new(path: &Path, text: &str) -> Result<Written, ToolError> {
    let (path, text) = (path.to_owned(), text.to_owned());
    blocking(move || publish(&path, &text)).await
}

fn publish(path: &Path, text: &str) -> io::Result<Written> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "the file has no folder"))?;
    // Its name does not end in `.toml`, so no loader takes it for a bot.
    let staged = dir.join(format!(".bot-{}.tmp", Uuid::new_v4().simple()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    // A hard link fails when the name is taken, which a rename does not.
    let linked = written.and_then(|()| fs::hard_link(&staged, path));
    let _ = fs::remove_file(&staged);
    match linked {
        Ok(()) => {
            // The name is durable once the folder is.
            fs::File::open(dir).and_then(|d| d.sync_all())?;
            Ok(Written::New)
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(match fs::read_to_string(path) {
            Ok(held) if held == text => Written::Same,
            _ => Written::Other,
        }),
        Err(e) => Err(e),
    }
}

/// Whether something is at `path`. A path that cannot be looked at counts as
/// something being there.
fn is_there(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

/// Runs file work off the runtime's threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, ToolError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ToolError::Unavailable)?
        .map_err(|error| {
            tracing::warn!(%error, "a bot file could not be written");
            ToolError::Unavailable
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bots_folder() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_appears_whole_and_leaves_nothing_else_behind() {
        let dir = bots_folder();
        let path = dir.path().join("scribe.toml");
        assert!(matches!(publish(&path, "a = 1\n").unwrap(), Written::New));
        assert_eq!(fs::read_to_string(&path).unwrap(), "a = 1\n");
        assert_eq!(names_in(dir.path()), ["scribe.toml"]);
    }

    #[test]
    fn the_same_file_again_is_the_same_call_and_another_is_refused() {
        let dir = bots_folder();
        let path = dir.path().join("scribe.toml");
        publish(&path, "a = 1\n").unwrap();
        assert!(matches!(publish(&path, "a = 1\n").unwrap(), Written::Same));
        assert!(matches!(publish(&path, "a = 2\n").unwrap(), Written::Other));
        assert_eq!(fs::read_to_string(&path).unwrap(), "a = 1\n");
        assert_eq!(names_in(dir.path()), ["scribe.toml"]);
    }

    #[test]
    fn a_name_that_is_taken_is_never_replaced_even_by_a_file_that_is_not_a_bot() {
        let dir = bots_folder();
        let path = dir.path().join("scribe.toml");
        fs::write(&path, "not what was written").unwrap();
        assert!(matches!(publish(&path, "a = 1\n").unwrap(), Written::Other));
        assert_eq!(fs::read_to_string(&path).unwrap(), "not what was written");
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_an_error_and_not_a_file() {
        let dir = bots_folder();
        let path = dir.path().join("missing").join("scribe.toml");
        assert!(publish(&path, "a = 1\n").is_err());
    }

    #[test]
    fn a_path_that_cannot_be_looked_at_counts_as_taken() {
        let dir = bots_folder();
        assert!(!is_there(&dir.path().join("none.soul.md")));
        fs::write(dir.path().join("some.soul.md"), "a soul").unwrap();
        assert!(is_there(&dir.path().join("some.soul.md")));
    }
}
