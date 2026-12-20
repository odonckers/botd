//! `botd soul`: read a bot's soul, and change it.

use std::io::{IsTerminal, Read};
use std::process::{Command as Process, ExitCode};

use botd_client::domain::{BotName, ConfigChange};
use botd_config::{Dir, XdgPaths};
use clap::{Args, Subcommand};

use crate::exit;

#[derive(Subcommand)]
pub enum Command {
    /// Print a bot's soul.
    Show(Show),
    /// Change a bot's soul: in `$EDITOR`, or from standard input when it is
    /// not a terminal.
    Edit(Edit),
}

#[derive(Args)]
pub struct Show {
    /// The bot.
    bot: BotName,
}

#[derive(Args)]
pub struct Edit {
    /// The bot.
    bot: BotName,
}

pub fn run(command: Command) -> ExitCode {
    let paths = match XdgPaths::from_env() {
        Ok(paths) => paths,
        Err(error) => return failed(error),
    };
    match command {
        Command::Show(Show { bot }) => show(&paths, &bot),
        Command::Edit(Edit { bot }) => edit(&paths, bot),
    }
}

fn failed(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("botd: {message}");
    ExitCode::from(exit::FAILURE)
}

fn current(paths: &XdgPaths, bot: &BotName) -> Result<String, String> {
    let loaded = botd_config::bots::load(paths)
        .map_err(|problem| format!("{}: {}", problem.path.display(), problem.reason))?;
    let declared = loaded
        .bots
        .iter()
        .find(|b| b.name.as_str() == bot.as_str())
        .ok_or_else(|| format!("there is no bot called {bot}"))?;
    match declared.soul.path() {
        None => Err(format!("{bot} has no soul: its `soul` key is empty")),
        Some(path) => botd_config::read_file_text(path).map_err(|e| e.to_string()),
    }
}

fn show(paths: &XdgPaths, bot: &BotName) -> ExitCode {
    match current(paths, bot) {
        Ok(text) if text.is_empty() => failed(format!("{bot} has no soul yet")),
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => failed(message),
    }
}

fn edit(paths: &XdgPaths, bot: BotName) -> ExitCode {
    let text = if std::io::stdin().is_terminal() {
        match in_editor(paths, &bot) {
            Ok(text) => text,
            Err(message) => return failed(message),
        }
    } else {
        let mut text = String::new();
        if let Err(error) = std::io::stdin().read_to_string(&mut text) {
            return failed(format!("reading standard input: {error}"));
        }
        text
    };
    crate::configure::make(paths, &ConfigChange::Soul { bot, text })
}

/// The soul as the person left it in `$EDITOR`.
fn in_editor(paths: &XdgPaths, bot: &BotName) -> Result<String, String> {
    let editor = std::env::var("EDITOR")
        .ok()
        .filter(|e| !e.is_empty())
        .ok_or_else(|| "set $EDITOR, or pipe the new soul in on standard input".to_owned())?;
    let before = current(paths, bot).unwrap_or_default();
    // The runtime directory is the person's alone, so no one else reads or
    // swaps the file while it is open.
    let dir = paths.dir(Dir::Runtime);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = dir.join(format!("soul-{bot}-{}.md", std::process::id()));
    std::fs::write(&file, &before).map_err(|e| e.to_string())?;
    let status = Process::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$0\""))
        .arg(&file)
        .status();
    let edited = match status {
        Ok(status) if status.success() => std::fs::read_to_string(&file).map_err(|e| e.to_string()),
        Ok(_) => Err(format!("{editor} did not finish, so the soul is as it was")),
        Err(error) => Err(format!("starting {editor}: {error}")),
    };
    let _ = std::fs::remove_file(&file);
    edited
}
