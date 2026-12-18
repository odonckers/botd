//! Changing a setting, a bot's file or a soul.
//!
//! A change is worked out first against the files as they are now: which file
//! it is for, the text before and after, and the diff. Nothing is written
//! until the change is done, so the same plan serves the person's own change,
//! an agent's change, and the approval that shows what a held change would
//! do. A change is made by the config crate's one editor, which checks the
//! result against the schema and replaces the file whole or not at all, and
//! each one is a `config.changed` step with its diff.

use std::path::{Path, PathBuf};

use botd_config::{Change, FileKind, diff};
use botd_domain::{ConfigChange, ConfigFile, ConfigOutcome, Origin, StepKind};
use serde_json::json;

use crate::Engine;
use crate::access::Directory;
use crate::steps::Whose;

/// Why a change could not be planned or made.
#[derive(Debug)]
pub(crate) enum ConfigError {
    /// The change cannot be made as asked. The sentence says why and what
    /// would work.
    Invalid(String),
    /// botd could not read or write the files now. The cause is in its log.
    Unavailable,
}

impl ConfigError {
    pub(crate) fn invalid(why: impl Into<String>) -> Self {
        Self::Invalid(why.into())
    }

    fn from_config(error: &botd_config::Error) -> Self {
        match error {
            botd_config::Error::Invalid(_) => Self::Invalid(error.to_string()),
            botd_config::Error::NoHome | botd_config::Error::Io { .. } => {
                tracing::warn!(%error, "a configuration file could not be changed");
                Self::Unavailable
            }
        }
    }
}

/// What the change writes.
#[derive(Clone, Debug)]
enum Write {
    /// A key of a file with a schema.
    Key(FileKind, Change),
    /// The whole text of a soul.
    Soul(String),
}

/// A change worked out against the files as they are now.
#[derive(Debug)]
pub(crate) struct Planned {
    /// The file, which the person recognises by its path under the folder.
    pub(crate) file: PathBuf,
    /// The file as it is shown: `config.toml`, `bots/writer.toml`.
    pub(crate) shown_file: String,
    write: Write,
    pub(crate) before: String,
    pub(crate) after: String,
    /// The key holds a secret, so no diff of it is shown or kept.
    pub(crate) secret: bool,
}

impl Planned {
    /// The key changed, for a change of a file with a schema.
    pub(crate) fn key(&self) -> Option<&str> {
        match &self.write {
            Write::Key(_, change) => Some(change.key()),
            Write::Soul(_) => None,
        }
    }

    pub(crate) fn kind(&self) -> Option<FileKind> {
        match &self.write {
            Write::Key(kind, _) => Some(*kind),
            Write::Soul(_) => None,
        }
    }

    /// What the change does to the file, as lines that start with a space,
    /// `-` or `+`.
    pub(crate) fn diff(&self) -> String {
        if self.secret {
            "(the value is a secret and is not shown)\n".to_owned()
        } else {
            diff::unified(&self.before, &self.after)
        }
    }

    /// Whether the file already says what the change says.
    pub(crate) fn changes_nothing(&self) -> bool {
        self.before == self.after
    }

    /// The change, as the person reads it before they say yes: whole.
    pub(crate) fn shown(&self) -> String {
        let what = match &self.write {
            Write::Key(_, Change::Set { key, .. }) => format!("Set `{key}`"),
            Write::Key(_, Change::Unset { key }) => format!("Remove `{key}`"),
            Write::Soul(_) => "Replace the soul".to_owned(),
        };
        format!("{what} in `{}`:\n\n{}", self.shown_file, self.diff())
    }

    /// A line for the log.
    pub(crate) fn summary(&self) -> String {
        match &self.write {
            Write::Key(_, Change::Set { key, .. }) => format!("set `{key}` in {}", self.shown_file),
            Write::Key(_, Change::Unset { key }) => {
                format!("removed `{key}` from {}", self.shown_file)
            }
            Write::Soul(_) => format!("replaced the soul in {}", self.shown_file),
        }
    }
}

/// The folder of the files and what is declared in them, which a plan is
/// made against.
pub(crate) struct Folder<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) bots: &'a Directory,
}

impl Folder<'_> {
    /// Works out `change` against the files as they are now. Blocks on the
    /// file system.
    pub(crate) fn plan(&self, change: &ConfigChange) -> Result<Planned, ConfigError> {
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

    fn keyed(&self, file: &ConfigFile, change: Change) -> Result<Planned, ConfigError> {
        let (kind, path, shown) = match file {
            ConfigFile::Settings => (
                FileKind::Config,
                self.dir.join("config.toml"),
                "config.toml".to_owned(),
            ),
            ConfigFile::Bot { name } => {
                let name = name.as_str();
                if self.bots.named(name).is_none() {
                    return Err(no_such("bot", name));
                }
                (
                    FileKind::Bot,
                    self.dir.join("bots").join(format!("{name}.toml")),
                    format!("bots/{name}.toml"),
                )
            }
            ConfigFile::Profile { name } => {
                botd_config::value::Name::new(name).map_err(ConfigError::Invalid)?;
                let path = self.dir.join("profiles").join(format!("{name}.toml"));
                if !path.is_file() {
                    return Err(no_such("profile", name));
                }
                (FileKind::Profile, path, format!("profiles/{name}.toml"))
            }
        };
        let applied =
            botd_config::preview(kind, &path, &change).map_err(|e| ConfigError::from_config(&e))?;
        Ok(Planned {
            file: path,
            shown_file: shown,
            write: Write::Key(kind, change),
            before: applied.before,
            after: applied.after,
            secret: applied.secret,
        })
    }

    fn soul(&self, bot: &str, text: &str) -> Result<Planned, ConfigError> {
        let Some(declared) = self.bots.named(bot) else {
            return Err(no_such("bot", bot));
        };
        let Some(path) = declared.soul.path() else {
            return Err(ConfigError::invalid(format!(
                "`{bot}` has no soul: its `soul` key is empty, so there is no file to write."
            )));
        };
        let before = botd_config::read_file_text(path).map_err(|e| ConfigError::from_config(&e))?;
        Ok(Planned {
            file: path.to_owned(),
            shown_file: shown_soul(self.dir, path),
            write: Write::Soul(text.to_owned()),
            before,
            after: text.to_owned(),
            secret: false,
        })
    }

    /// Whether the soul of `bot` is the file the bot has of its own, and not
    /// one other bots read too.
    pub(crate) fn soul_is_its_own(&self, bot: &str, file: &Path) -> bool {
        file == self.dir.join("bots").join(format!("{bot}.soul.md"))
    }
}

fn shown_soul(dir: &Path, path: &Path) -> String {
    path.strip_prefix(dir).unwrap_or(path).display().to_string()
}

fn no_such(what: &str, name: &str) -> ConfigError {
    ConfigError::invalid(format!(
        "There is no {what} file called `{name}`, and `bot config` only changes a file that is there."
    ))
}

/// What making the change did to the file.
pub(crate) struct Made {
    pub(crate) before: String,
    pub(crate) after: String,
}

impl Planned {
    /// Writes the change. The file is read again under the editor's lock, so
    /// what is made is what the file said at that moment. Blocks on the file
    /// system.
    pub(crate) fn make(&self) -> Result<Made, ConfigError> {
        let (before, after) = match &self.write {
            Write::Key(kind, change) => {
                let applied = botd_config::apply(*kind, &self.file, change, || {})
                    .map_err(|e| ConfigError::from_config(&e))?;
                (applied.before, applied.after)
            }
            Write::Soul(text) => botd_config::replace_text(&self.file, text, || {})
                .map_err(|e| ConfigError::from_config(&e))?,
        };
        Ok(Made { before, after })
    }
}

impl Engine {
    /// Records what a change did, as a step by `origin`. The diff is the
    /// one of the files as they were when the change was made.
    pub(crate) fn record_change(
        &self,
        whose: Option<&Whose>,
        origin: &Origin,
        planned: &Planned,
        made: &Made,
    ) -> String {
        let diff = if planned.secret {
            planned.diff()
        } else {
            diff::unified(&made.before, &made.after)
        };
        let body = json!({
            "file": planned.shown_file,
            "key": planned.key(),
            "diff": diff,
        });
        let summary = planned.summary();
        let step = match whose {
            Some(whose) => whose.point(StepKind::ConfigChanged, summary),
            None => botd_store::NewStep::point(origin.clone(), StepKind::ConfigChanged, summary),
        };
        self.shared.steps.record(step.with_body(body));
        diff
    }

    /// A change the person asks for: made as asked, with no access to
    /// check, and recorded. The person's `by` is the connection's, which no
    /// request can change.
    pub async fn configure_as_person(
        &self,
        by: Origin,
        change: ConfigChange,
    ) -> Result<ConfigOutcome, String> {
        let directory = self.directory();
        let Some(dir) = directory.config_dir().map(Path::to_owned) else {
            return Err("this server cannot write its settings".to_owned());
        };
        let engine = self.clone();
        let origin = by.clone();
        let done = tokio::task::spawn_blocking(move || {
            let folder = Folder {
                dir: &dir,
                bots: &directory,
            };
            let planned = folder.plan(&change)?;
            if planned.changes_nothing() {
                return Ok(None);
            }
            let made = planned.make()?;
            Ok::<_, ConfigError>(Some((planned, made)))
        })
        .await
        .map_err(|_| "botd could not do that now. Try again in a moment.".to_owned())?;
        match done {
            Ok(None) => Ok(ConfigOutcome::Unchanged),
            Ok(Some((planned, made))) => {
                let diff = engine.record_change(None, &origin, &planned, &made);
                Ok(ConfigOutcome::Changed { diff })
            }
            Err(ConfigError::Invalid(why)) => Err(why),
            Err(ConfigError::Unavailable) => {
                Err("botd could not do that now. Try again in a moment.".to_owned())
            }
        }
    }
}
