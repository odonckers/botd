//! `configure`: a bot changes a setting, a key of a bot's file or a soul,
//! through `bot`.
//!
//! The call is checked in this order: whether the bot's `configure` reaches
//! the file, whether the change is one no agent makes, whether it would give
//! any bot more access than the asking bot has, and what holds it for the
//! person's yes: a change to access, to a gate, to a permission mode or to a
//! soul that is `ask`, anything that can run commands or reach out, and any
//! change at all when `configure` is in the bot's `ask_before`. A held change
//! is an approval that shows the whole diff, and is made only if the files
//! still read as the person read them.

use std::fmt::Write as _;

use botd_config::schema::Access;
use botd_config::value::{PermissionMode as FileMode, SoulPolicy};
use botd_config::{BotDocument, FileKind, careful};
use botd_domain::{
    APPROVAL_LIMIT, ConfigChange, ConfigFile, ConfigOutcome, PermissionMode, StepKind,
};
use serde_json::{Value, json};

use super::{AgentTool, Caller, ToolError, refuse};
use crate::Engine;
use crate::access::Subject;
use crate::bots::BotDecl;
use crate::configure::{ConfigError, Folder, Planned};

impl Engine {
    /// A bot's change, as the server hands it over from `bot`: the thread
    /// that runs `bot` is the bot's own, in a turn.
    pub async fn configure_for_agent(
        &self,
        thread: botd_domain::ThreadId,
        change: ConfigChange,
    ) -> Result<ConfigOutcome, ToolError> {
        let arguments = serde_json::to_value(&change).map_err(|_| ToolError::Unavailable)?;
        let done = self
            .call_tool(thread, AgentTool::Configure, Some(arguments))
            .await?;
        match done.get("decision") {
            Some(decision) if done.get("waiting").is_some() => Ok(ConfigOutcome::Waiting {
                decision: serde_json::from_value(decision.clone())
                    .map_err(|_| ToolError::Unavailable)?,
            }),
            _ => serde_json::from_value(done).map_err(|_| ToolError::Unavailable),
        }
    }

    pub(super) async fn configure(
        &self,
        caller: &Caller,
        change: ConfigChange,
    ) -> Result<Value, ToolError> {
        let me = &caller.decl;
        let directory = caller.directory.clone();
        let Some(dir) = directory.config_dir().map(std::path::Path::to_owned) else {
            return refuse("This server cannot write settings.");
        };
        let target = target_of(&change);
        let subject = match &target {
            Target::Settings => Subject::Settings,
            Target::Bot(name) => match directory.named(name) {
                Some(bot) => Subject::Bot(bot),
                // A bot the caller does not reach is told the same as one
                // that does not exist.
                None => return self.refuse_config(caller, &change, no_reach(name)),
            },
        };
        if let Err(why) = directory.configure_reach(me, subject) {
            return self.refuse_config(caller, &change, why);
        }
        let planned = {
            let (directory, asked) = (directory.clone(), change.clone());
            let planned = tokio::task::spawn_blocking(move || {
                Folder {
                    dir: &dir,
                    bots: &directory,
                }
                .plan(&asked)
            })
            .await
            .map_err(|_| ToolError::Unavailable)?;
            match planned {
                Ok(planned) => planned,
                Err(ConfigError::Invalid(why)) => return self.refuse_config(caller, &change, why),
                Err(ConfigError::Unavailable) => return Err(ToolError::Unavailable),
            }
        };
        let waits = match Self::check_change(caller, subject, &change, &planned) {
            Ok(waits) => waits,
            Err(why) => return self.refuse_config(caller, &change, why),
        };
        if planned.changes_nothing() {
            return unchanged();
        }
        let mut what = planned.shown();
        if let Some(why) = waits {
            let _ = writeln!(what, "\nThis waits for your yes because {why}.");
        }
        if what.chars().count() > APPROVAL_LIMIT {
            return self.refuse_config(
                caller,
                &change,
                "The change is too large for the person to read whole. Make it in smaller changes."
                    .to_owned(),
            );
        }
        if let Some(waiting) = self
            .hold(
                caller,
                AgentTool::Configure,
                &change,
                None,
                what,
                waits.is_some(),
            )
            .await?
        {
            return Ok(waiting);
        }
        let planned = std::sync::Arc::new(planned);
        let made = {
            let planned = std::sync::Arc::clone(&planned);
            tokio::task::spawn_blocking(move || planned.make())
                .await
                .map_err(|_| ToolError::Unavailable)?
        };
        match made {
            Ok(made) => {
                let diff =
                    self.record_change(Some(&caller.whose()), &caller.origin, &planned, &made);
                serde_json::to_value(ConfigOutcome::Changed { diff })
                    .map_err(|_| ToolError::Unavailable)
            }
            Err(ConfigError::Invalid(why)) => refuse(why),
            Err(ConfigError::Unavailable) => Err(ToolError::Unavailable),
        }
    }

    /// What the change may not do, or why it waits for the person: `Err`
    /// is a refusal, `Ok(Some(why))` a change that waits whatever the
    /// bot's file says.
    fn check_change(
        caller: &Caller,
        subject: Subject<'_>,
        change: &ConfigChange,
        planned: &Planned,
    ) -> Result<Option<&'static str>, String> {
        let me = &caller.decl;
        let directory = &caller.directory;
        if planned.secret {
            return Err("A setting that holds a secret is the person's to set.".to_owned());
        }
        if let Some(kind) = planned.kind()
            && let Some(key) = planned.key()
            && let Some(why) = careful::never_for_an_agent(kind, key)
        {
            return Err(format!("No agent changes `{key}`: {why}."));
        }
        if let ConfigChange::Soul { bot, .. } = change {
            let Subject::Bot(target) = subject else {
                return Err("A soul is a bot's.".to_owned());
            };
            let dir = directory.config_dir().unwrap_or(std::path::Path::new(""));
            let own = Folder {
                dir,
                bots: directory,
            }
            .soul_is_its_own(bot.as_str(), &planned.file);
            if !own {
                return Err(format!(
                    "The soul of `{bot}` is a file other bots read too, so only the person changes it."
                ));
            }
            return match target.access.soul {
                SoulPolicy::Locked => Err(format!(
                    "`{bot}` has `soul = \"locked\"` in its `[access]` table: only the person \
                     changes its soul."
                )),
                SoulPolicy::Ask => Ok(Some("a soul changes only with it")),
                SoulPolicy::Tell => Ok(None),
            };
        }
        if let (Subject::Bot(target), Some(FileKind::Bot)) = (subject, planned.kind()) {
            widening_of_a_bot_file(directory, me, target, planned)?;
        }
        if planned.kind() == Some(FileKind::Profile) {
            let text = &planned.after;
            if let Ok(profile) = botd_config::schema::ProfileFile::parse(&planned.file, text)
                && let Some(mode) = profile.permission_mode
            {
                within_mode(me, mode)?;
            }
        }
        Ok(planned
            .kind()
            .zip(planned.key())
            .and_then(|(kind, key)| careful::why_it_waits(kind, key)))
    }

    /// Refuses a change, and records that it did, with the file and the key.
    /// The sentence says what would allow it.
    fn refuse_config<T>(
        &self,
        caller: &Caller,
        change: &ConfigChange,
        why: String,
    ) -> Result<T, ToolError> {
        let (file, key) = describe(change);
        self.shared.steps.record(
            caller
                .whose()
                .point(
                    StepKind::BotAccessRefused,
                    format!("configure refused: {why}"),
                )
                .with_body(json!({"file": file, "key": key})),
        );
        refuse(why)
    }
}

fn unchanged() -> Result<Value, ToolError> {
    serde_json::to_value(ConfigOutcome::Unchanged).map_err(|_| ToolError::Unavailable)
}

/// What a change is of, for the check of what the bot may configure.
enum Target {
    Settings,
    Bot(String),
}

fn target_of(change: &ConfigChange) -> Target {
    match change {
        ConfigChange::Set { file, .. } | ConfigChange::Unset { file, .. } => match file {
            ConfigFile::Settings | ConfigFile::Profile { .. } => Target::Settings,
            ConfigFile::Bot { name } => Target::Bot(name.as_str().to_owned()),
        },
        ConfigChange::Soul { bot, .. } => Target::Bot(bot.as_str().to_owned()),
    }
}

fn describe(change: &ConfigChange) -> (String, Option<String>) {
    match change {
        ConfigChange::Set { file, key, .. } | ConfigChange::Unset { file, key } => {
            (file_name(file), Some(key.clone()))
        }
        ConfigChange::Soul { bot, .. } => (format!("the soul of {bot}"), None),
    }
}

fn file_name(file: &ConfigFile) -> String {
    match file {
        ConfigFile::Settings => "config.toml".to_owned(),
        ConfigFile::Bot { name } => format!("bots/{name}.toml"),
        ConfigFile::Profile { name } => format!("profiles/{name}.toml"),
    }
}

fn no_reach(name: &str) -> String {
    format!(
        "Your `configure` does not reach `{name}`. Ask the person to add `{name}`, or a group \
         that holds it, to `configure` in your `[access]` table."
    )
}

/// Checks that a change to a bot's file gives no bot more than `me` has.
fn widening_of_a_bot_file(
    directory: &crate::access::Directory,
    me: &BotDecl,
    target: &BotDecl,
    planned: &Planned,
) -> Result<(), String> {
    let old = BotDocument::parse(&planned.file, &planned.before)
        .map_or_else(|_| Access::none(), |document| document.access);
    let new = BotDocument::parse(&planned.file, &planned.after)
        .map_err(|_| "The file would not load.".to_owned())?;
    directory.widening(me, target, &old, &new.access)?;
    if let Some(mode) = new.file.permission_mode {
        within_mode(me, mode)?;
    }
    Ok(())
}

/// A permission mode no wider than the asking bot's own.
fn within_mode(me: &BotDecl, mode: FileMode) -> Result<(), String> {
    let asked = domain_mode(mode);
    if asked > me.permission_mode {
        return Err(format!(
            "You run in {} mode and may not give a bot or a profile the wider {asked} mode.",
            me.permission_mode
        ));
    }
    Ok(())
}

const fn domain_mode(mode: FileMode) -> PermissionMode {
    match mode {
        FileMode::ApprovalRequired => PermissionMode::ApprovalRequired,
        FileMode::AutoAcceptEdits => PermissionMode::AutoAcceptEdits,
        FileMode::Auto => PermissionMode::Auto,
        FileMode::FullAccess => PermissionMode::FullAccess,
    }
}
