//! `configure`: a bot changes a setting, a key of a bot's file or a soul,
//! through `bot`.
//!
//! The call is checked in this order: whether the bot's `configure` reaches
//! the file, then what the change is, as the schema and the files say it:
//! [`judge`] answers that it is done at once, that it waits for the person's
//! yes, or that no yes would allow it. A held change is an approval that shows
//! the whole diff, and is made only if the files still read as the person
//! read them.

use std::fmt::Write as _;

use botd_config::bots::names_own_soul;
use botd_config::value::{PermissionMode as FileMode, SoulPolicy};
use botd_config::{AgentPolicy, BotDocument, FileKind};
use botd_domain::{
    APPROVAL_LIMIT, ConfigChange, ConfigFile, ConfigOutcome, PermissionMode, StepKind, ThreadId,
};
use serde_json::json;

use super::gate::Verdict;
use super::{AgentTool, Caller, ToolError};
use crate::Engine;
use crate::configure::{ConfigError, Folder, Planned, Subject};

/// What a refusal of the seat or the turn means to the caller of `bot`.
fn refusal(error: ToolError) -> ConfigError {
    match error {
        ToolError::Refused(why) => ConfigError::Forbidden(why),
        ToolError::Unavailable => ConfigError::Unavailable,
    }
}

impl Engine {
    /// A bot's change, as the server hands it over from `bot`: the thread
    /// that runs `bot` is the bot's own, in a turn.
    pub async fn configure_for_agent(
        &self,
        thread: ThreadId,
        change: ConfigChange,
    ) -> Result<ConfigOutcome, ConfigError> {
        let seat = self.seat(thread).await.map_err(refusal)?;
        if !seat.audience.allows(AgentTool::Configure) {
            return Err(ConfigError::Forbidden(
                "This command is the bot's own: a worker cannot change settings. Tell your bot \
                 what should change, in your last message."
                    .to_owned(),
            ));
        }
        let caller = seat.in_turn(self).await.map_err(refusal)?;
        self.configure(&caller, change).await
    }

    pub(super) async fn configure(
        &self,
        caller: &Caller,
        change: ConfigChange,
    ) -> Result<ConfigOutcome, ConfigError> {
        let directory = caller.directory.clone();
        let Some(folder) = directory.folder() else {
            return Err(self.refused(
                caller,
                &change,
                ConfigError::Invalid("This server cannot write settings.".to_owned()),
            ));
        };
        let subject = Subject::of(&change);
        if let Err(why) = directory.configure_reach(&caller.decl, subject) {
            return Err(self.refused(caller, &change, ConfigError::Forbidden(why)));
        }
        let planned = {
            let (folder, asked) = (folder.clone(), change.clone());
            tokio::task::spawn_blocking(move || folder.plan(&asked))
                .await
                .map_err(|_| ConfigError::Unavailable)?
                .map_err(|error| self.refused(caller, &change, error))?
        };
        let verdict = judge(caller, subject, &change, &planned, &folder);
        if let Verdict::Denied(why) = &verdict {
            return Err(self.refused(caller, &change, ConfigError::Forbidden(why.clone())));
        }
        if planned.changes_nothing() {
            return Ok(ConfigOutcome::Unchanged);
        }
        let mut what = planned.shown();
        if let Verdict::Waits(why) = &verdict {
            let _ = writeln!(what, "\nThis waits for your yes because {why}.");
        }
        if what.chars().count() > APPROVAL_LIMIT {
            let error = ConfigError::Invalid(
                "The change is too large for the person to read whole. Make it in smaller changes."
                    .to_owned(),
            );
            return Err(self.refused(caller, &change, error));
        }
        if let Some(held) = self
            .hold(caller, AgentTool::Configure, &change, None, what, verdict)
            .await
            .map_err(refusal)?
        {
            return Ok(ConfigOutcome::Waiting {
                decision: held.decision,
            });
        }
        self.apply_planned(Some(&caller.whose()), &caller.origin, planned)
            .await
    }

    /// Records that a change was refused, with the file and the key, and
    /// hands the refusal back. The sentence says what would allow it.
    fn refused(&self, caller: &Caller, change: &ConfigChange, error: ConfigError) -> ConfigError {
        let (file, key) = describe(change);
        self.shared.steps.record(
            caller
                .whose()
                .point(
                    StepKind::BotAccessRefused,
                    format!("configure refused: {error}"),
                )
                .with_body(json!({"file": file, "key": key})),
        );
        error
    }
}

/// What the change is, once planned: done at once, held for the person, or
/// never done for an agent.
fn judge(
    caller: &Caller,
    subject: Subject<'_>,
    change: &ConfigChange,
    planned: &Planned,
    folder: &Folder,
) -> Verdict {
    let denied = |why: String| Verdict::Denied(why);
    if let ConfigChange::Soul { bot, .. } = change {
        return judge_soul(caller, bot.as_str(), planned, folder);
    }
    let Some(key) = planned.key() else {
        return denied("Only a setting or a soul can be changed.".to_owned());
    };
    if key.secret() {
        return denied("A setting that holds a secret is the person's to set.".to_owned());
    }
    let mut waits = match key.agent() {
        AgentPolicy::Never(why) => {
            return denied(format!("No agent changes `{}`: {why}.", key.path()));
        }
        AgentPolicy::Held(why) => Some(why.to_owned()),
        AgentPolicy::Free => None,
    };
    let me = &caller.decl;
    let directory = &caller.directory;
    match (key.kind(), subject) {
        (FileKind::Bot, Subject::Bot(name)) => {
            let Ok(new) = BotDocument::parse(planned.file(), planned.after()) else {
                return denied("The file would not load.".to_owned());
            };
            let old = BotDocument::parse(planned.file(), planned.before()).ok();
            let soul_of = |document: &BotDocument| document.file.soul.clone().unwrap_or_default();
            let (was, now) = (old.as_ref().map(soul_of), soul_of(&new));
            // Only a change of the soul is judged by where it points: a bot
            // whose soul the person pointed elsewhere is edited as any other.
            if was.as_deref() != Some(now.as_str())
                && !now.is_empty()
                && !names_own_soul(name, &now)
            {
                return denied(format!(
                    "A soul an agent points a bot at is the bot's own file, `bots/{name}.soul.md`: \
                     any other file is the person's to name."
                ));
            }
            let target = directory.named(name);
            let before = old.as_ref().map(|document| &document.access);
            if let Err(why) = directory.check_access(me, target, before, &new.access) {
                return denied(why);
            }
            let moved = before.is_none_or(|old| old.reports_to != new.access.reports_to);
            if moved && name != me.name.as_str() {
                waits = Some(format!(
                    "{}; it also puts `{name}` below you, which widens your own reach: `{name}` \
                     joins the bots your `reports`, `team` and `oversee` name",
                    waits.unwrap_or_default()
                ));
            }
            if waits.is_none()
                && name != me.name.as_str()
                && let Some(why) = target.map_or_else(
                    || Some(format!("`{name}` is not a bot botd runs")),
                    |target| directory.outranks(me, target),
                )
            {
                waits = Some(why);
            }
            let (old_mode, new_mode) = (
                old.as_ref()
                    .and_then(|document| document.file.permission_mode),
                new.file.permission_mode,
            );
            if let Err(why) = within_mode(caller, old_mode, new_mode) {
                return denied(why);
            }
        }
        (FileKind::Profile, _) => {
            let mode_of = |text: &str| {
                botd_config::schema::ProfileFile::parse(planned.file(), text)
                    .ok()
                    .and_then(|profile| profile.permission_mode)
            };
            if let Err(why) =
                within_mode(caller, mode_of(planned.before()), mode_of(planned.after()))
            {
                return denied(why);
            }
        }
        _ => {}
    }
    waits.map_or(Verdict::Free, Verdict::Waits)
}

fn judge_soul(caller: &Caller, bot: &str, planned: &Planned, folder: &Folder) -> Verdict {
    let Some(target) = caller.directory.named(bot) else {
        return Verdict::Denied("A soul is a bot's.".to_owned());
    };
    if !folder.soul_is_its_own(bot, planned.file()) {
        return Verdict::Denied(format!(
            "The soul of `{bot}` is a file other bots may read too, so only the person changes it."
        ));
    }
    if let Some(other) = folder.soul_shared_with(bot, planned.file()) {
        return Verdict::Denied(format!(
            "`{other}` reads the soul of `{bot}` too, so only the person changes it."
        ));
    }
    match target.access.soul {
        SoulPolicy::Locked => Verdict::Denied(format!(
            "`{bot}` has `soul = \"locked\"` in its `[access]` table: only the person changes \
             its soul."
        )),
        SoulPolicy::Ask => Verdict::Waits("a soul changes only with it".to_owned()),
        SoulPolicy::Tell => Verdict::Free,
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

/// Refuses a permission mode that is wider than the asking bot's own and
/// wider than the one the file gave before. A file with no mode takes the
/// one `[threads]` gives, so removing a mode counts as setting that one.
fn within_mode(
    caller: &Caller,
    old: Option<FileMode>,
    new: Option<FileMode>,
) -> Result<(), String> {
    let fallback = caller.directory.default_permission_mode();
    let applies = |mode: Option<FileMode>| mode.map_or(fallback, domain_mode);
    let (was, asked) = (applies(old), applies(new));
    if asked > caller.decl.permission_mode && asked > was {
        return Err(format!(
            "You run in {} mode and may not give a bot or a profile the wider {asked} mode.",
            caller.decl.permission_mode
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
