//! `bot memory`: see and fix what a bot remembers, through the server's
//! `curate_memory`, and store a bot's token for a memory server over TCP.

use std::fmt::Write as _;
use std::io::{IsTerminal, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use botd_client::Client;
use botd_client::domain::{
    BotName, Memory, MemoryAnswer, MemoryCall, MemoryChange, MemoryExport, MemoryFile, MemoryId,
    MemoryImport, MemoryPage, MemoryQuery, MemoryRefusal, Mind,
};
use botd_config::{Location, XdgPaths};
use clap::{Args, Subcommand};

use crate::session::{Failed, fail, run};

/// The largest page the memory protocol allows.
const MOST: u16 = 500;

#[derive(Args)]
pub struct MemoryArgs {
    /// Work on your own mind, which every bot reads, instead of the bot's.
    #[arg(long, global = true)]
    person: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List memories, newest first.
    List {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        /// Only memories of this kind: episode, fact, intent or trait. Repeatable.
        #[arg(long)]
        kind: Vec<String>,
        /// Only pinned memories.
        #[arg(long)]
        pinned: bool,
        /// At most this many, 1 to 500.
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u16).range(1..=500))]
        limit: u16,
    },
    /// List the memories that match the words, best match first.
    Search {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        #[arg(required = true)]
        words: Vec<String>,
    },
    /// Show one memory, by its id or a unique start of it.
    Show {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        id: String,
    },
    /// Open a memory's text in $EDITOR, and save it when it changed.
    Edit {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        id: String,
    },
    /// Make a memory stand in every priming.
    Pin {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        id: String,
    },
    /// Let a pinned memory go.
    Unpin {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        id: String,
    },
    /// Forget a memory.
    Forget {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        id: String,
    },
    /// Write the mind to a folder as Markdown files.
    Export {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        dir: PathBuf,
    },
    /// Add a folder of Markdown files to the mind. A file whose id the mind
    /// holds replaces that memory.
    Import {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
        dir: PathBuf,
    },
    /// Store the bot's token for a memory server reached over TCP, read
    /// from standard input.
    Login {
        #[arg(value_parser = BotName::new)]
        bot: BotName,
    },
}

pub fn memory(args: MemoryArgs, flags: &[String]) -> ExitCode {
    let mind = if args.person { Mind::Person } else { Mind::Bot };
    if let Command::Login { bot } = &args.command {
        return match login(bot) {
            Ok(()) => ExitCode::SUCCESS,
            Err(Failed(code)) => code,
        };
    }
    // Read before connecting, so a folder that cannot be read sends nothing.
    let files = match &args.command {
        Command::Import { dir, .. } => match folder(dir) {
            Ok(files) => files,
            Err(e) => return fail(e).0,
        },
        _ => Vec::new(),
    };
    run(flags, async move |client| {
        let curator = Curator { client, mind };
        match args.command {
            Command::List {
                bot,
                kind,
                pinned,
                limit,
            } => {
                let query = MemoryQuery {
                    kinds: kind,
                    pinned,
                    limit: Some(limit),
                    ..MemoryQuery::default()
                };
                curator.list(&bot, query).await
            }
            Command::Search { bot, words } => {
                let query = MemoryQuery {
                    text: Some(words.join(" ")),
                    ..MemoryQuery::default()
                };
                curator.list(&bot, query).await
            }
            Command::Show { bot, id } => {
                let id = curator.resolve(&bot, &id).await?;
                let memory = curator.memory(&bot, MemoryCall::Read { id }).await?;
                print!("{}", shown(&memory));
                Ok(())
            }
            Command::Edit { bot, id } => {
                let id = curator.resolve(&bot, &id).await?;
                curator.edit(&bot, id).await
            }
            Command::Pin { bot, id } => {
                let id = curator.resolve(&bot, &id).await?;
                curator.memory(&bot, MemoryCall::Pin { id }).await?;
                eprintln!("pinned {id}");
                Ok(())
            }
            Command::Unpin { bot, id } => {
                let id = curator.resolve(&bot, &id).await?;
                curator.memory(&bot, MemoryCall::Unpin { id }).await?;
                eprintln!("unpinned {id}");
                Ok(())
            }
            Command::Forget { bot, id } => {
                let id = curator.resolve(&bot, &id).await?;
                match curator.call(&bot, MemoryCall::Forget { id }).await? {
                    MemoryAnswer::Forgotten => {}
                    other => return Err(unexpected(&other)),
                }
                eprintln!("forgot {id}");
                Ok(())
            }
            Command::Export { bot, dir } => curator.export(&bot, &dir).await,
            Command::Import { bot, dir } => curator.import(&bot, &dir, files).await,
            Command::Login { .. } => unreachable!("handled without a server"),
        }
    })
}

/// A connection to the server, curating one mind.
struct Curator {
    client: Client,
    mind: Mind,
}

impl Curator {
    /// Makes one call. The server's error (a call the memory server does
    /// not offer, or memory that is unavailable) and the memory server's
    /// refusal are reported as they are.
    async fn call(&self, bot: &BotName, call: MemoryCall) -> Result<MemoryAnswer, Failed> {
        match self
            .client
            .curate_memory(bot.clone(), self.mind, call)
            .await
            .map_err(fail)?
        {
            MemoryAnswer::Refused {
                code: MemoryRefusal::Unauthorized,
                message,
            } => Err(fail(format!(
                "{message} (a memory server over TCP needs `bot memory login {bot}`)"
            ))),
            MemoryAnswer::Refused { message, .. } => Err(fail(message)),
            answer => Ok(answer),
        }
    }

    async fn memory(&self, bot: &BotName, call: MemoryCall) -> Result<Memory, Failed> {
        match self.call(bot, call).await? {
            MemoryAnswer::Memory { memory } => Ok(memory),
            other => Err(unexpected(&other)),
        }
    }

    async fn page(
        &self,
        bot: &BotName,
        query: MemoryQuery,
    ) -> Result<(Vec<Memory>, Option<String>), Failed> {
        match self.call(bot, MemoryCall::List(query)).await? {
            MemoryAnswer::Page(MemoryPage { memories, next }) => Ok((memories, next)),
            other => Err(unexpected(&other)),
        }
    }

    async fn list(&self, bot: &BotName, query: MemoryQuery) -> Result<(), Failed> {
        let (memories, next) = self.page(bot, query).await?;
        if memories.is_empty() {
            eprintln!("no memories");
        }
        for memory in &memories {
            println!("{}", line(memory));
        }
        if next.is_some() {
            eprintln!("there are more; raise --limit to see them");
        }
        Ok(())
    }

    /// The id `given` names: a whole id, or the start of exactly one
    /// memory's id in the mind.
    async fn resolve(&self, bot: &BotName, given: &str) -> Result<MemoryId, Failed> {
        if let Ok(id) = given.parse() {
            return Ok(id);
        }
        let mut found = Vec::new();
        let mut cursor = None;
        loop {
            let query = MemoryQuery {
                limit: Some(MOST),
                cursor,
                ..MemoryQuery::default()
            };
            let (memories, next) = self.page(bot, query).await?;
            found.extend(
                memories
                    .iter()
                    .map(|m| m.id)
                    .filter(|id| starts(*id, given)),
            );
            match next {
                Some(next) if found.len() < 2 => cursor = Some(next),
                _ => break,
            }
        }
        match found.as_slice() {
            [id] => Ok(*id),
            [] => Err(fail(format!("no memory's id starts with {given}"))),
            _ => Err(fail(format!(
                "{given} starts more than one memory's id; give more of it"
            ))),
        }
    }

    async fn edit(&self, bot: &BotName, id: MemoryId) -> Result<(), Failed> {
        let memory = self.memory(bot, MemoryCall::Read { id }).await?;
        let edited = in_editor(&memory).map_err(fail)?;
        if edited == memory.content {
            eprintln!("no change");
            return Ok(());
        }
        let change = MemoryChange {
            content: Some(edited),
            ..MemoryChange::default()
        };
        self.memory(bot, MemoryCall::Edit { id, change }).await?;
        eprintln!("saved {id}");
        Ok(())
    }

    async fn export(&self, bot: &BotName, dir: &Path) -> Result<(), Failed> {
        let files = match self.call(bot, MemoryCall::Export).await? {
            MemoryAnswer::Exported(MemoryExport { files }) => files,
            other => return Err(unexpected(&other)),
        };
        for file in &files {
            let path = within(dir, &file.path).map_err(fail)?;
            write_private(&path, &file.content)
                .map_err(|e| fail(format!("{}: {e}", path.display())))?;
        }
        eprintln!("exported {} memories to {}", files.len(), dir.display());
        Ok(())
    }

    async fn import(
        &self,
        bot: &BotName,
        dir: &Path,
        files: Vec<MemoryFile>,
    ) -> Result<(), Failed> {
        let (imported, refused) = match self.call(bot, MemoryCall::Import { files }).await? {
            MemoryAnswer::Imported(MemoryImport { imported, refused }) => (imported, refused),
            other => return Err(unexpected(&other)),
        };
        eprintln!("imported {imported} memories from {}", dir.display());
        if refused.is_empty() {
            return Ok(());
        }
        for file in &refused {
            eprintln!("bot: {}: {}", file.path, file.message);
        }
        Err(fail(format!("{} files were not imported", refused.len())))
    }
}

/// Whether `given` is the start of `id`, either written with or without
/// its dashes, as a priming's ref is.
fn starts(id: MemoryId, given: &str) -> bool {
    let digits = |s: &str| s.replace('-', "").to_ascii_lowercase();
    digits(&id.to_string()).starts_with(&digits(given))
}

fn unexpected(answer: &MemoryAnswer) -> Failed {
    fail(format!(
        "the server answered with something else: {answer:?}"
    ))
}

/// One memory on one line: its id, kind, whether it is pinned, and the
/// start of its text.
fn line(memory: &Memory) -> String {
    let first = memory.content.lines().next().unwrap_or("");
    let mut text: String = first.chars().take(72).collect();
    if text != memory.content.trim_end() {
        text.push('…');
    }
    let pin = if memory.pinned { "pinned" } else { "" };
    format!("{}  {:<8} {pin:<6}  {text}", memory.id, memory.kind)
}

/// One memory in full.
fn shown(memory: &Memory) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "id:       {}", memory.id);
    let _ = writeln!(out, "mind:     {}", memory.mind);
    let _ = writeln!(out, "kind:     {}", memory.kind);
    let _ = writeln!(
        out,
        "pinned:   {}",
        if memory.pinned { "yes" } else { "no" }
    );
    let _ = writeln!(
        out,
        "source:   {}, written by {}",
        memory.source_type, memory.written_by
    );
    let _ = writeln!(out, "recorded: {}", memory.recorded_at);
    let _ = writeln!(out, "updated:  {}", memory.updated_at);
    if let Some(valid_to) = &memory.valid_to {
        let _ = writeln!(out, "until:    {valid_to}");
    }
    let _ = writeln!(out, "\n{}", memory.content);
    out
}

/// The memory's text after the person edited it in `$EDITOR`. A line feed
/// the editor added at the end is taken off again.
fn in_editor(memory: &Memory) -> Result<String, String> {
    let path = std::env::temp_dir().join(format!("bot-memory-{}.md", memory.id));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let edited = (|| {
        file.write_all(memory.content.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        drop(file);
        let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".to_owned());
        let status = std::process::Command::new("sh")
            .args(["-c", &format!("{editor} \"$1\""), "sh"])
            .arg(&path)
            .status()
            .map_err(|e| format!("starting {editor}: {e}"))?;
        if !status.success() {
            return Err(format!("{editor} failed ({status}); nothing was saved"));
        }
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    })();
    let _ = std::fs::remove_file(&path);
    let mut edited = edited?;
    if edited.ends_with('\n') && !memory.content.ends_with('\n') {
        edited.pop();
    }
    Ok(edited)
}

/// `relative` under `dir`, refusing a path the memory server gave that
/// would leave it.
fn within(dir: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    let inside = path.components().all(|c| matches!(c, Component::Normal(_)));
    if relative.is_empty() || !inside {
        return Err(format!(
            "the memory server named a file outside the folder: {relative}"
        ));
    }
    Ok(dir.join(path))
}

/// Writes an exported file readable by its owner only, in folders that
/// are too. A symlink where the file goes is refused, not followed.
fn write_private(path: &Path, content: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)?;
    // An existing file keeps its mode through open.
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(content.as_bytes())
}

/// Every Markdown file under `dir`, at its path relative to `dir`.
fn folder(dir: &Path) -> Result<Vec<MemoryFile>, String> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(at) = pending.pop() {
        let entries = std::fs::read_dir(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        for entry in entries {
            let path = entry.map_err(|e| format!("{}: {e}", at.display()))?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == "md") {
                let content = std::fs::read_to_string(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let relative = path.strip_prefix(dir).unwrap_or(&path);
                let parts: Vec<String> = relative
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                files.push(MemoryFile {
                    path: parts.join("/"),
                    content,
                });
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Stores the bot's token, read from standard input, in the token file,
/// keeping the other bots' tokens. The file is the user's alone.
fn login(bot: &BotName) -> Result<(), Failed> {
    let paths = XdgPaths::from_env().map_err(fail)?;
    let path = paths.path(Location::MemoryTokens);
    let token = read_token(bot).map_err(|e| fail(format!("reading the token: {e}")))?;
    if token.is_empty() || token.chars().any(char::is_control) {
        return Err(fail("the token is empty or holds a control character"));
    }
    let mut tokens: toml_edit::DocumentMut = match std::fs::metadata(&path) {
        Ok(meta) => {
            if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
                return Err(fail(format!(
                    "{} must be yours and readable only by you; fix it with `chmod 600 {}`",
                    path.display(),
                    path.display()
                )));
            }
            std::fs::read_to_string(&path)
                .map_err(|e| fail(format!("{}: {e}", path.display())))?
                .parse()
                .map_err(|e| fail(format!("{}: {e}", path.display())))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml_edit::DocumentMut::new(),
        Err(e) => return Err(fail(format!("{}: {e}", path.display()))),
    };
    tokens[bot.as_str()] = toml_edit::value(token);
    let dir = path.parent().expect("the token file is in a folder");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| fail(format!("{}: {e}", dir.display())))?;
    let temporary = path.with_extension("toml.tmp");
    let _ = std::fs::remove_file(&temporary);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(tokens.to_string().as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, &path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(fail(format!("{}: {e}", path.display())));
    }
    eprintln!("stored the token for {bot} in {}", path.display());
    Ok(())
}

/// One line from standard input, without echo when it is a terminal.
fn read_token(bot: &BotName) -> std::io::Result<String> {
    let stdin = std::io::stdin();
    let mut text = String::new();
    if stdin.is_terminal() {
        eprint!("token for {bot}: ");
        let before = rustix::termios::tcgetattr(&stdin)?;
        let mut quiet = before.clone();
        quiet.local_modes.remove(rustix::termios::LocalModes::ECHO);
        rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &quiet)?;
        let read = stdin.read_line(&mut text);
        let _ = rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &before);
        eprintln!();
        read?;
    } else {
        stdin.lock().read_to_string(&mut text)?;
    }
    Ok(text.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn an_id_is_found_by_its_start_with_or_without_dashes() {
        let id: MemoryId = "01938a6e-7c2b-7f3d-9e41-2a5b6c7d8e9f".parse().unwrap();
        for given in ["01938a6e", "01938a6e-7c", "01938a6e7c", "01938A6E7C2B7F"] {
            assert!(starts(id, given), "{given}");
        }
        assert!(!starts(id, "01938a6e7d"));
    }

    #[test]
    fn an_exported_file_is_the_owners_alone_and_a_symlink_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes/a.md");
        write_private(&path, "one").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);

        let elsewhere = dir.path().join("elsewhere");
        std::fs::write(&elsewhere, "kept").unwrap();
        let link = dir.path().join("b.md");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert!(write_private(&link, "two").is_err());
        assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "kept");
    }
}
