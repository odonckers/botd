//! Changing a setting, a bot's file or a soul.
//!
//! A change is worked out first against the files as they are now: which file
//! it is for, the text before and after, and the diff. Nothing is written
//! until the change is done, so the same plan serves the person's own change,
//! an agent's change, the approval that shows what a held change would do,
//! and the command line when no server runs. A change is made by the config
//! crate's one editor, which checks the result against the schema, refuses to
//! write when the file is no longer the text that was planned, and replaces
//! the file whole or not at all. Each change a server makes is a
//! `config.changed` step with its diff.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use botd_config::{Change, FileKind, ResolvedKey, bots, diff};
use botd_domain::{ConfigChange, ConfigFile, ConfigOutcome, Origin, StepKind};
use serde_json::json;

use crate::Engine;
use crate::steps::Whose;

/// Why a change could not be planned or made.
#[derive(Debug)]
pub enum ConfigError {
    /// The change cannot be made as asked. The sentence says why and what
    /// would work.
    Invalid(String),
    /// The change is wrong in what was typed, an argument rather than a file.
    Usage(String),
    /// The file changed after the change was planned, so nothing was written.
    /// Planning again makes the change on what the file says now.
    Stale(String),
    /// The asker's access does not allow the change. The sentence says which
    /// key would.
    Forbidden(String),
    /// botd could not read or write the files now. The cause is in its log.
    Unavailable,
}

impl ConfigError {
    pub(crate) fn invalid(why: impl Into<String>) -> Self {
        Self::Invalid(why.into())
    }

    fn from_config(error: &botd_config::Error) -> Self {
        match error {
            botd_config::Error::Invalid(_) if error.is_argument_error() => {
                Self::Usage(error.to_string())
            }
            botd_config::Error::Invalid(_) => Self::Invalid(error.to_string()),
            botd_config::Error::Changed(_) => Self::Stale(error.to_string()),
            botd_config::Error::NoHome | botd_config::Error::Io { .. } => {
                tracing::warn!(%error, "a configuration file could not be changed");
                Self::Unavailable
            }
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) | Self::Usage(why) | Self::Stale(why) | Self::Forbidden(why) => {
                f.write_str(why)
            }
            Self::Unavailable => f.write_str("botd could not do that now. Try again in a moment."),
        }
    }
}

impl std::error::Error for ConfigError {}

/// What a change is a change of, for the check of what its maker may
/// configure.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Subject<'a> {
    /// `config.toml` and the presets.
    Settings,
    /// A bot's file or soul, by the bot's name.
    Bot(&'a str),
}

impl Subject<'_> {
    /// What `change` is of.
    pub(crate) fn of(change: &ConfigChange) -> Subject<'_> {
        match change {
            ConfigChange::Set { file, .. } | ConfigChange::Unset { file, .. } => match file {
                ConfigFile::Settings | ConfigFile::Preset { .. } => Subject::Settings,
                ConfigFile::Bot { name } => Subject::Bot(name.as_str()),
            },
            ConfigChange::Soul { bot, .. } => Subject::Bot(bot.as_str()),
        }
    }
}

/// What the change writes.
#[derive(Clone, Debug)]
enum Write {
    /// A key of a file with a schema.
    Key(ResolvedKey, Change),
    Presentation(std::sync::Arc<botd_config::BotPresentation>),
    /// The whole text of a soul.
    Soul(String),
}

/// A change worked out against the files as they are now.
#[derive(Debug)]
pub struct Planned {
    /// The file, which the person recognises by its path under the folder.
    file: PathBuf,
    /// The file as it is shown: `config.toml`, `bots/writer.toml`.
    shown_file: String,
    write: Write,
    before: String,
    after: String,
    /// What the change does to the file, safe to show.
    diff: String,
}

impl Planned {
    /// The key changed, for a change of a file with a schema.
    pub(crate) fn key(&self) -> Option<&ResolvedKey> {
        match &self.write {
            Write::Key(key, _) => Some(key),
            Write::Presentation(_) | Write::Soul(_) => None,
        }
    }

    pub(crate) fn file(&self) -> &Path {
        &self.file
    }

    pub(crate) fn before(&self) -> &str {
        &self.before
    }

    pub(crate) fn after(&self) -> &str {
        &self.after
    }

    /// Whether the file already says what the change says.
    pub fn changes_nothing(&self) -> bool {
        self.before == self.after
    }

    /// The change, as the person reads it before they say yes: whole.
    pub(crate) fn shown(&self) -> String {
        let what = match &self.write {
            Write::Key(key, Change::Set { .. }) => format!("Set `{}`", key.path()),
            Write::Key(key, Change::Unset { .. }) => format!("Remove `{}`", key.path()),
            Write::Presentation(_) => "Edit description and animation".to_owned(),
            Write::Soul(_) => "Replace the soul".to_owned(),
        };
        format!("{what} in `{}`:\n\n{}", self.shown_file, self.diff)
    }

    /// A line for the log.
    fn summary(&self) -> String {
        match &self.write {
            Write::Key(key, Change::Set { .. }) => {
                format!("set `{}` in {}", key.path(), self.shown_file)
            }
            Write::Key(key, Change::Unset { .. }) => {
                format!("removed `{}` from {}", key.path(), self.shown_file)
            }
            Write::Presentation(_) => {
                format!("edited description and animation in {}", self.shown_file)
            }
            Write::Soul(_) => format!("replaced the soul in {}", self.shown_file),
        }
    }

    /// Writes the change, if the file still says what it said when the
    /// change was planned, and nothing otherwise. The file is read again
    /// under the editor's lock, so what is made is what was planned.
    /// `waiting` is called once if another edit holds the lock. Blocks on
    /// the file system.
    pub fn make(&self, waiting: impl FnOnce()) -> Result<Made, ConfigError> {
        let (before, after, diff, restricted) = match &self.write {
            Write::Key(key, change) => {
                let applied =
                    botd_config::apply(key.kind(), &self.file, change, Some(&self.before), waiting)
                        .map_err(|e| ConfigError::from_config(&e))?;
                (
                    applied.before,
                    applied.after,
                    applied.diff,
                    applied.restricted,
                )
            }
            Write::Presentation(plan) => {
                plan.apply(waiting)
                    .map_err(|e| ConfigError::from_config(&e))?;
                (
                    self.before.clone(),
                    self.after.clone(),
                    self.diff.clone(),
                    false,
                )
            }
            Write::Soul(text) => {
                let (before, after) =
                    botd_config::replace_text(&self.file, text, Some(&self.before), waiting)
                        .map_err(|e| ConfigError::from_config(&e))?;
                let diff = diff::unified(&before, &after);
                (before, after, diff, false)
            }
        };
        Ok(Made {
            file: self.file.clone(),
            before,
            after,
            diff,
            restricted,
        })
    }
}

/// What making the change did to the file.
#[derive(Debug)]
pub struct Made {
    file: PathBuf,
    before: String,
    after: String,
    diff: String,
    restricted: bool,
}

impl Made {
    /// What the change came to, for whoever asked.
    pub fn outcome(&self) -> ConfigOutcome {
        if self.before == self.after {
            ConfigOutcome::Unchanged
        } else {
            ConfigOutcome::Changed {
                diff: self.diff.clone(),
            }
        }
    }

    /// The file, when it was readable by others and is now the owner's
    /// alone, because the change wrote a secret to it.
    pub fn restricted(&self) -> Option<&Path> {
        self.restricted.then_some(self.file.as_path())
    }
}

/// The folder of the files, and which bots have which soul, which a plan is
/// made against.
#[derive(Clone)]
pub struct Folder {
    dir: PathBuf,
    /// Each declared bot, and where its soul is, if it has one.
    souls: BTreeMap<String, Option<PathBuf>>,
}

/// Where a change's file is.
struct Located {
    kind: FileKind,
    path: PathBuf,
    shown: String,
}

impl Folder {
    /// The folder `dir` holds `config.toml`, `bots/` and `presets/`; `bots`
    /// are the declared bots and their souls.
    pub fn new(dir: &Path, bots: impl IntoIterator<Item = (String, Option<PathBuf>)>) -> Self {
        Self {
            dir: dir.to_owned(),
            souls: bots.into_iter().collect(),
        }
    }

    /// Works out `change` against the files as they are now. Blocks on the
    /// file system.
    pub fn plan(&self, change: &ConfigChange) -> Result<Planned, ConfigError> {
        change
            .check()
            .map_err(|rejection| ConfigError::invalid(format!("{rejection}.")))?;
        match change {
            ConfigChange::Set { file, key, value } => self.keyed(
                file,
                Change::Set {
                    key: key.clone(),
                    value: value.clone(),
                },
            ),
            ConfigChange::Unset { file, key } => {
                self.keyed(file, Change::Unset { key: key.clone() })
            }
            ConfigChange::Soul { bot, text } => self.soul(bot.as_str(), text),
        }
    }

    /// The file `file` names, which the person edits: settings need not
    /// exist yet, a bot's file or a preset must.
    fn locate(&self, file: &ConfigFile) -> Result<Located, ConfigError> {
        let (kind, path, shown, what, name) = match file {
            ConfigFile::Settings => {
                return Ok(Located {
                    kind: FileKind::Config,
                    path: self.dir.join("config.toml"),
                    shown: "config.toml".to_owned(),
                });
            }
            ConfigFile::Bot { name } => (
                FileKind::Bot,
                self.dir.join("bots").join(format!("{name}.toml")),
                format!("bots/{name}.toml"),
                "bot",
                name.as_str(),
            ),
            ConfigFile::Preset { name } => {
                botd_config::value::Name::new(name).map_err(ConfigError::Invalid)?;
                (
                    FileKind::Preset,
                    self.dir.join("presets").join(format!("{name}.toml")),
                    format!("presets/{name}.toml"),
                    "preset",
                    name.as_str(),
                )
            }
        };
        if !path.is_file() {
            return Err(no_such(what, name));
        }
        Ok(Located { kind, path, shown })
    }

    fn keyed(&self, file: &ConfigFile, change: Change) -> Result<Planned, ConfigError> {
        let Located { kind, path, shown } = self.locate(file)?;
        let applied =
            botd_config::preview(kind, &path, &change).map_err(|e| ConfigError::from_config(&e))?;
        Ok(Planned {
            file: path,
            shown_file: shown,
            write: Write::Key(applied.key, change),
            before: applied.before,
            after: applied.after,
            diff: applied.diff,
        })
    }

    fn soul(&self, bot: &str, text: &str) -> Result<Planned, ConfigError> {
        let Some(soul) = self.souls.get(bot) else {
            return Err(no_such("bot", bot));
        };
        let Some(path) = soul else {
            return Err(ConfigError::invalid(format!(
                "`{bot}` has no soul: its `soul` key is empty, so there is no file to write."
            )));
        };
        let before = botd_config::read_file_text(path).map_err(|e| ConfigError::from_config(&e))?;
        Ok(Planned {
            file: path.clone(),
            shown_file: path
                .strip_prefix(&self.dir)
                .unwrap_or(path)
                .display()
                .to_string(),
            write: Write::Soul(text.to_owned()),
            diff: diff::unified(&before, text),
            before,
            after: text.to_owned(),
        })
    }

    /// The preset `name`, read and checked as the person's file says it now.
    /// Blocks on the file system.
    pub fn preset(&self, name: &str) -> Result<botd_config::schema::PresetFile, String> {
        let name = botd_config::value::Name::new(name)?.as_str().to_owned();
        let path = self.dir.join("presets").join(format!("{name}.toml"));
        if !path.is_file() {
            return Err(format!("There is no preset called `{name}`."));
        }
        let text = botd_config::read_file_text(&path).map_err(|e| e.to_string())?;
        botd_config::schema::PresetFile::parse(&path, &text).map_err(|problems| {
            let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
            format!("The preset `{name}` does not load: {}", lines.join("; "))
        })
    }

    /// Whether `file` is the soul `bot` has of its own, and not a file its
    /// `soul` key points somewhere else.
    pub(crate) fn soul_is_its_own(&self, bot: &str, file: &Path) -> bool {
        file == bots::own_soul(&self.dir, bot)
    }

    /// The name of another bot that reads the soul file `file`, if there is
    /// one: a soul that bots share is the person's to change.
    pub(crate) fn soul_shared_with(&self, bot: &str, file: &Path) -> Option<&str> {
        self.souls
            .iter()
            .find(|(name, soul)| name.as_str() != bot && soul.as_deref() == Some(file))
            .map(|(name, _)| name.as_str())
    }
}

fn no_such(what: &str, name: &str) -> ConfigError {
    ConfigError::invalid(format!(
        "There is no {what} file called `{name}`, and `botd config` only changes a file that is there."
    ))
}

impl Engine {
    /// Makes a planned change and records what it did, as a step by
    /// `origin`. It is the one place a change is made and logged, for the
    /// person's change and an agent's alike. The diff is the one of the files
    /// as they were when the change was made.
    pub(crate) async fn apply_planned(
        &self,
        whose: Option<&Whose>,
        origin: &Origin,
        planned: Planned,
    ) -> Result<ConfigOutcome, ConfigError> {
        let planned = std::sync::Arc::new(planned);
        let made = {
            let planned = std::sync::Arc::clone(&planned);
            tokio::task::spawn_blocking(move || planned.make(|| {}))
                .await
                .map_err(|_| ConfigError::Unavailable)??
        };
        let outcome = made.outcome();
        if let ConfigOutcome::Changed { diff } = &outcome {
            let body = json!({
                "file": planned.shown_file,
                "key": planned.key().map(ResolvedKey::path),
                "diff": diff,
            });
            let summary = planned.summary();
            let step = match whose {
                Some(whose) => whose.point(StepKind::ConfigChanged, summary),
                None => {
                    botd_store::NewStep::point(origin.clone(), StepKind::ConfigChanged, summary)
                }
            };
            self.shared.steps.record(step.with_body(body));
        }
        Ok(outcome)
    }

    /// A change the person asks for: made as asked, with no access to
    /// check, and recorded. The person's `by` is the connection's, which no
    /// request can change.
    pub async fn configure_as_person(
        &self,
        by: Origin,
        change: ConfigChange,
    ) -> Result<ConfigOutcome, ConfigError> {
        let Some(folder) = self.directory().folder() else {
            return Err(ConfigError::invalid(
                "this server cannot write its settings",
            ));
        };
        let planned = tokio::task::spawn_blocking(move || folder.plan(&change))
            .await
            .map_err(|_| ConfigError::Unavailable)??;
        if planned.changes_nothing() {
            return Ok(ConfigOutcome::Unchanged);
        }
        self.apply_planned(None, &by, planned).await
    }
}

/// Only approved fields can become file changes. The caller cannot supply a key.
pub enum FormEdit {
    Description(Option<String>),
    Avatar(Option<botd_config::value::Avatar>),
    Presentation {
        description: Option<String>,
        avatar: Option<botd_config::value::Avatar>,
    },
}

/// One outstanding form per authenticated connection. Never serialize or
/// log this value. The server retains only one bounded file until disconnect,
/// replacement or submission.
pub struct BotForm {
    bot: botd_domain::BotId,
    name: botd_domain::BotName,
    path: PathBuf,
    before: String,
    pub revision: String,
    pub description: Option<String>,
    pub avatar: Option<botd_config::value::Avatar>,
}

fn conflict() -> ConfigError {
    ConfigError::Stale("Read the bot settings again.".into())
}

impl Engine {
    fn form_target(
        &self,
        bot: botd_domain::BotId,
    ) -> Result<(Folder, botd_domain::BotName), ConfigError> {
        let directory = self.directory();
        let name = directory.unique(bot).ok_or_else(conflict)?.name.clone();
        Ok((directory.folder().ok_or(ConfigError::Unavailable)?, name))
    }

    pub async fn read_bot_settings(&self, bot: botd_domain::BotId) -> Result<BotForm, ConfigError> {
        self.read_bot_document(bot).await.map(|(form, _)| form)
    }

    async fn read_bot_document(
        &self,
        bot: botd_domain::BotId,
    ) -> Result<(BotForm, botd_config::BotDocument), ConfigError> {
        let (folder, name) = self.form_target(bot)?;
        tokio::task::spawn_blocking(move || {
            let path = folder.locate(&ConfigFile::Bot { name: name.clone() })?.path;
            if path.is_symlink() {
                return Err(ConfigError::Unavailable);
            }
            let before =
                botd_config::read_file_text(&path).map_err(|_| ConfigError::Unavailable)?;
            let invalid = || ConfigError::invalid("Cannot read this bot file.");
            let doc = botd_config::BotDocument::parse(&path, &before).map_err(|_| invalid())?;
            let declared = doc
                .file
                .id
                .as_ref()
                .map(|id| uuid::Uuid::parse_str(id.as_str()))
                .transpose()
                .map_err(|_| invalid())?;
            let key = botd_config::value::Name::new(name.as_str()).map_err(|_| invalid())?;
            if bots::bot_id(&key, declared) != bot.as_uuid() {
                return Err(conflict());
            }
            let description =
                botd_config::BotDocument::explicit_description(&before).map_err(|_| invalid())?;
            let form = BotForm {
                bot,
                name,
                path,
                before,
                description,
                avatar: doc.file.avatar,
                revision: uuid::Uuid::new_v4().to_string(),
            };
            Ok((form, doc))
        })
        .await
        .map_err(|_| ConfigError::Unavailable)?
    }

    /// Match a saved revision against the current standing thread without
    /// exposing the document or its options. This is advisory, never a write.
    pub async fn checked_bot_profile(
        &self,
        form: &BotForm,
        bot: botd_domain::BotId,
        revision: &str,
        default_profile: Option<&botd_domain::ProfileId>,
        default_model: &botd_domain::ModelSelection,
    ) -> Result<botd_domain::ProfileId, ConfigError> {
        use botd_domain::{BotStream, ThreadRole, ThreadStream};
        if form.bot != bot || form.revision != revision {
            return Err(conflict());
        }
        let active = self
            .read(move |r| {
                let state: BotStream = r.load(bot)?;
                let Some(standing) = state.bot().and_then(|b| b.standing()) else {
                    return Ok(None);
                };
                let thread: ThreadStream = r.load(standing.thread)?;
                Ok(thread
                    .thread()
                    .filter(|t| {
                        !t.is_archived()
                            && t.role() == (ThreadRole::Standing { bot })
                            && t.profile() == standing.profile()
                    })
                    .map(|t| (t.profile().clone(), t.model().clone())))
            })
            .await
            .map_err(|_| ConfigError::Unavailable)?;
        let (profile, model) = active.ok_or(ConfigError::Unavailable)?;
        let (current, doc) = self.read_bot_document(bot).await.map_err(|_| conflict())?;
        if current.path != form.path || current.name != form.name || current.before != form.before {
            return Err(conflict());
        }
        let file = doc.file;
        let matches = match file
            .model
            .as_ref()
            .and_then(botd_config::value::ModelRef::parts)
        {
            Some((p, m)) => p == profile.0 && m == model.model.0,
            None => default_profile == Some(&profile) && default_model.model == model.model,
        };
        let options_match = file.model_options.as_ref().map_or_else(
            || default_model.options == model.options,
            |o| crate::presets::model_options(o) == model.options,
        );
        if !matches || !options_match {
            return Err(conflict());
        }
        Ok(profile)
    }

    /// Always use the locked path, even for a no-op.
    pub async fn save_bot_settings(
        &self,
        by: Origin,
        form: BotForm,
        bot: botd_domain::BotId,
        revision: &str,
        edit: FormEdit,
    ) -> Result<(), ConfigError> {
        if form.bot != bot || revision != form.revision {
            return Err(conflict());
        }
        let (folder, name) = self.form_target(bot)?;
        if name != form.name {
            return Err(conflict());
        }
        let planned = tokio::task::spawn_blocking(move || {
            let file = ConfigFile::Bot { name };
            if form.path.is_symlink()
                || folder.locate(&file)?.path != form.path
                || botd_config::read_file_text(&form.path).map_err(|_| conflict())? != form.before
            {
                return Err(conflict());
            }
            let (field, value) = match edit {
                FormEdit::Presentation {
                    description,
                    avatar,
                } => {
                    let located = folder.locate(&file)?;
                    if let Some(text) = &description {
                        ConfigChange::Set {
                            file,
                            key: "description".into(),
                            value: botd_config::quote_string(text),
                        }
                        .check()
                        .map_err(|e| ConfigError::invalid(e.to_string()))?;
                    }
                    let plan = botd_config::BotPresentation::plan(
                        &located.path,
                        &form.before,
                        description,
                        avatar,
                    )
                    .map_err(|e| ConfigError::from_config(&e))?;
                    return Ok(Planned {
                        file: located.path,
                        shown_file: located.shown,
                        before: form.before,
                        after: plan.after().to_owned(),
                        diff: plan.diff(),
                        write: Write::Presentation(std::sync::Arc::new(plan)),
                    });
                }
                FormEdit::Description(text) => ("description", text),
                FormEdit::Avatar(icon) => ("avatar", icon.map(|v| v.as_str().to_owned())),
            };
            let key = field.to_owned();
            let change = match value {
                Some(value) => ConfigChange::Set {
                    file,
                    key,
                    value: botd_config::quote_string(&value),
                },
                None => ConfigChange::Unset { file, key },
            };
            let plan = folder.plan(&change)?;
            if plan.before() != form.before {
                return Err(conflict());
            }
            Ok(plan)
        })
        .await
        .map_err(|_| ConfigError::Unavailable)??;
        self.apply_planned(None, &by, planned).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_soul_two_bots_read_is_shared_and_a_soul_of_its_own_is_not() {
        let dir = Path::new("/c");
        let shared = dir.join("bots/a.soul.md");
        let folder = Folder::new(
            dir,
            [
                ("a".to_owned(), Some(shared.clone())),
                ("b".to_owned(), Some(shared.clone())),
                ("c".to_owned(), Some(dir.join("bots/c.soul.md"))),
                ("d".to_owned(), None),
            ],
        );
        assert_eq!(folder.soul_shared_with("a", &shared), Some("b"));
        assert_eq!(
            folder.soul_shared_with("c", &dir.join("bots/c.soul.md")),
            None
        );
        assert!(folder.soul_is_its_own("a", &shared));
        assert!(!folder.soul_is_its_own("b", &shared));
    }

    #[test]
    fn a_change_is_refused_when_the_file_is_not_what_it_was_planned_on() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("config.toml"),
            "[schedule]\nmissed = \"run_once\"\n",
        )
        .unwrap();
        let folder = Folder::new(tmp.path(), []);
        let change = ConfigChange::Set {
            file: ConfigFile::Settings,
            key: "schedule.missed".to_owned(),
            value: "skip".to_owned(),
        };
        let planned = folder.plan(&change).unwrap();
        std::fs::write(
            tmp.path().join("config.toml"),
            "[schedule]\nmissed = \"run_once\"\ntimezone = \"UTC\"\n",
        )
        .unwrap();
        assert!(matches!(planned.make(|| {}), Err(ConfigError::Stale(_))));
        assert!(
            std::fs::read_to_string(tmp.path().join("config.toml"))
                .unwrap()
                .contains("timezone")
        );
    }
}
