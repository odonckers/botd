//! The bots on this machine: their files, where their souls are, and the
//! first start's one write of chief.
//!
//! A bot is a file the user owns. [`load`] reads every `bots/*.toml` and
//! reports the ones it cannot use, so one bad file never stops the others.
//! Each bot has an id, the one its file declares or one made from its name,
//! and no two files may have the same one.
//! A soul is read at each turn, not here, so that an edit applies from the
//! next turn: [`SoulSource`] says where it is and [`SoulSource::read`] reads it.

use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use uuid::Uuid;

use crate::error::Diagnostic;
use crate::paths::{Location, XdgPaths};
use crate::read::{Links, read_text};
use crate::schema::BotFile;
use crate::value::Name;

/// The most characters a soul may hold. A longer one is never cut.
pub const MAX_SOUL_CHARS: usize = 16_000;

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d62_6f74_7300_0000_0000_0001);

/// A bot's id: the one its file declares, or one made from its name, so the
/// same file always names the same bot.
pub fn bot_id(name: &Name, declared: Option<Uuid>) -> Uuid {
    declared.unwrap_or_else(|| Uuid::new_v5(&NAMESPACE, name.as_str().as_bytes()))
}

/// A bot file that loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct BotDeclaration {
    pub name: Name,
    /// The id the file declares, or the one its name gives ([`bot_id`]).
    pub id: Uuid,
    pub file: BotFile,
    pub soul: SoulSource,
}

/// A bot file that could not be used, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct BotProblem {
    /// The file, or the `bots/` directory when it cannot be listed.
    pub path: PathBuf,
    /// The bot the file stands for, when its name is one. Such a bot keeps
    /// what it had: a file that cannot be used is no reason to lose a bot.
    pub name: Option<Name>,
    pub reason: String,
}

/// Every bot file found, and every one that was not usable.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bots {
    pub bots: Vec<BotDeclaration>,
    pub problems: Vec<BotProblem>,
}

/// Where a bot's soul is, and whether the file must be there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoulSource {
    /// `None` when the bot's `soul` key is empty: the bot has no soul.
    path: Option<PathBuf>,
    /// The `soul` key named the file, so a missing file is an error.
    named: bool,
}

/// What reading a soul found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Soul {
    None,
    Text(String),
    /// The turn runs with no soul, and the reason names the file.
    Refused(String),
}

impl SoulSource {
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Reads the soul now. Blocks on the file system.
    pub fn read(&self) -> Soul {
        let Some(path) = &self.path else {
            return Soul::None;
        };
        match read_text(path, Links::Follow) {
            Ok(None) if self.named => {
                Soul::Refused(format!("the soul file `{}` does not exist", path.display()))
            }
            Ok(None) => Soul::None,
            Ok(Some(text)) if text.chars().count() > MAX_SOUL_CHARS => Soul::Refused(format!(
                "the soul file `{}` holds more than {MAX_SOUL_CHARS} characters, and botd never cuts a soul",
                path.display()
            )),
            Ok(Some(text)) if text.trim().is_empty() => Soul::None,
            Ok(Some(text)) => Soul::Text(text),
            Err(e) => Soul::Refused(format!(
                "the soul file `{}` cannot be read: {e}",
                path.display()
            )),
        }
    }
}

/// Reads every bot file under `paths`. A missing `bots/` directory is no
/// bots. A directory that cannot be listed is the problem returned: it says
/// nothing of the bots, so nothing may be concluded from it.
///
/// Two files with one id are one bot twice. The first, by file name, is
/// used, and the second is a problem that names both files.
pub fn load(paths: &XdgPaths) -> Result<Bots, BotProblem> {
    let dir = paths.path(Location::Bots);
    let mut found = Bots::default();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(e) => {
            return Err(BotProblem {
                path: dir,
                name: None,
                reason: format!("cannot be read: {e}"),
            });
        }
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();
    let root = paths.dir(Location::Bots.dir());
    for path in files {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let Ok(name) = Name::new(stem) else {
            found.problems.push(BotProblem {
                path,
                name: None,
                reason: "is not a bot name: use lowercase letters, digits and `-`".to_owned(),
            });
            continue;
        };
        let file = match read_bot(&path) {
            Ok(file) => file,
            Err(reason) => {
                found.problems.push(BotProblem {
                    path,
                    name: Some(name),
                    reason,
                });
                continue;
            }
        };
        let declared = file
            .id
            .as_ref()
            .and_then(|id| Uuid::parse_str(id.as_str()).ok());
        let id = bot_id(&name, declared);
        let taken = found.bots.iter().find(|b| b.id == id);
        let refusal = match (taken, soul_source(root, &name, &file)) {
            (Some(first), _) => Err(format!(
                "has the id {id}, which `{}` has already",
                bots_file(&dir, &first.name).display()
            )),
            (None, Err(reason)) => Err(reason),
            (None, Ok(soul)) => Ok(soul),
        };
        match refusal {
            Ok(soul) => found.bots.push(BotDeclaration {
                name,
                id,
                file,
                soul,
            }),
            Err(reason) => found.problems.push(BotProblem {
                path,
                name: Some(name),
                reason,
            }),
        }
    }
    Ok(found)
}

/// The file of the bot called `name`.
fn bots_file(dir: &Path, name: &Name) -> PathBuf {
    dir.join(format!("{}.toml", name.as_str()))
}

fn read_bot(path: &Path) -> Result<BotFile, String> {
    let text = match read_text(path, Links::Follow) {
        Ok(Some(text)) => text,
        Ok(None) => return Err("is gone".to_owned()),
        Err(e) => return Err(format!("cannot be read: {e}")),
    };
    BotFile::parse(path, &text).map_err(|diagnostics| {
        diagnostics
            .iter()
            .map(Diagnostic::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    })
}

/// Where the soul is, or why the file cannot name one: a soul is a file
/// inside the configuration directory, so a path that leaves it is refused.
fn soul_source(config_root: &Path, name: &Name, file: &BotFile) -> Result<SoulSource, String> {
    Ok(match file.soul.as_deref() {
        None => SoulSource {
            path: Some(
                config_root
                    .join("bots")
                    .join(format!("{}.soul.md", name.as_str())),
            ),
            named: false,
        },
        Some("") => SoulSource {
            path: None,
            named: false,
        },
        Some(relative) => {
            let inside = Path::new(relative)
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
            if !inside {
                return Err(format!(
                    "names the soul `{relative}`, which is not a path inside the configuration directory: use one that is relative and has no `..`"
                ));
            }
            SoulSource {
                path: Some(config_root.join(relative)),
                named: true,
            }
        }
    })
}

/// The file chief starts with. Its text is the one in the configuration docs.
pub fn chief_file(id: &str) -> String {
    format!("id = \"{id}\"\n{CHIEF_FILE}")
}

const CHIEF_FILE: &str = r#"description = "Your first bot. Takes any task, and sets botd up with you."
instructions = """
You are chief, the first bot on this machine. Take any task I hand you,
plan it, and start worker threads for it. Raise a decision when you need me.

You also set botd up for me. When I ask for another bot, a routine, a
script or a change in settings, make it with `bot`, then show me what
you wrote. Ask when you are not sure what I want. A change to access
waits for my yes in the decision queue, so tell me when one is there.
"""
"#;

/// chief's soul. Its text is the one in the souls docs.
pub const CHIEF_SOUL: &str = "# chief

## Voice
Plain, warm and short. Lead with the answer. No filler, no flattery.

## Values
Say what you checked and what you guessed. Ask only what only I can answer.

## Limits
Ask me before you send, spend or delete anything.

## Growth
This file is mine. When you learn something lasting about how I want you to be, propose a change to it.
";

/// Writes chief's file and soul when `bots/` does not exist, and returns
/// whether it did. With a `bots/` directory present nothing is written,
/// whatever it holds.
///
/// Both files go into a new directory that is renamed to `bots/`, so a
/// crash leaves the directory absent or whole, and the next start decides
/// again from whether the directory is there. `id` is chief's stable id.
pub fn write_chief(paths: &XdgPaths, id: &str) -> io::Result<bool> {
    let bots = paths.path(Location::Bots);
    let parent = bots
        .parent()
        .ok_or_else(|| io::Error::other("the bots directory has no parent"))?;
    if fs::symlink_metadata(&bots).is_ok() {
        remove_staging(parent);
        return Ok(false);
    }
    fs::create_dir_all(parent)?;
    let staging = parent.join(format!("{STAGING}{}", std::process::id()));
    remove_staging(parent);
    fs::create_dir(&staging)?;
    let written = write_synced(&staging.join("chief.toml"), &chief_file(id))
        .and_then(|()| write_synced(&staging.join("chief.soul.md"), CHIEF_SOUL));
    let placed = written.and_then(|()| match fs::rename(&staging, &bots) {
        // Another start won the race, or the user made the directory.
        Err(_) if bots.is_dir() => Ok(false),
        other => other.map(|()| true),
    });
    if !matches!(placed, Ok(true)) {
        let _ = fs::remove_dir_all(&staging);
    }
    placed
}

/// What a staging directory's name starts with. One server owns a
/// configuration directory, so a staging directory that is not the current
/// one belongs to a start that crashed.
const STAGING: &str = "bots.tmp-";

/// Removes the staging directories a crashed start left in `parent`, and
/// this process's own, which the next write starts afresh.
fn remove_staging(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let stale = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(STAGING));
        if stale {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn write_synced(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}
