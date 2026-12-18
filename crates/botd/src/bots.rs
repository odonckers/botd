//! `bot bots`, and how the other commands find a bot's standing thread.

use std::process::ExitCode;

use botd_client::domain::ThreadId;
use botd_client::protocol::{BotSummary, ShellSnapshot, ThreadStatus};
use clap::Args;

use crate::session::{Failed, fail, run_configured, shell};

#[derive(Args)]
pub struct Bots {
    /// Print JSON, for scripts.
    #[arg(long)]
    json: bool,
}

/// The bot named `name` and the thread it stands in.
pub(crate) fn standing(shell: &ShellSnapshot, name: &str) -> Result<(ThreadId, String), Failed> {
    let Some(bot) = shell.bots.iter().find(|b| b.name == name) else {
        let known: Vec<&str> = shell.bots.iter().map(|b| b.name.as_str()).collect();
        return Err(fail(if known.is_empty() {
            format!("no bot is called {name}, and the server has none")
        } else {
            format!("no bot is called {name}; the bots are {}", known.join(", "))
        }));
    };
    let thread = bot.standing_thread.ok_or_else(|| {
        fail(format!(
            "{name} has no standing thread yet; the server makes it when it starts"
        ))
    })?;
    let home = shell
        .threads
        .iter()
        .find(|t| t.id == thread)
        .and_then(|t| shell.project(t.project))
        .map(|p| p.root.clone())
        .ok_or_else(|| fail(format!("{name}'s standing thread has no project")))?;
    Ok((thread, home))
}

pub fn list(args: &Bots, flags: &[String]) -> ExitCode {
    run_configured(flags, async move |client, _, config| {
        let shell = shell(&client).await?;
        if args.json {
            let json = serde_json::to_string_pretty(&shell.bots)
                .map_err(|e| fail(format!("writing JSON: {e}")))?;
            println!("{json}");
            return Ok(());
        }
        if shell.bots.is_empty() {
            eprintln!("no bots; add a file to the bots directory");
        }
        for bot in &shell.bots {
            let mark = if config.bots.default.as_str() == bot.name {
                " (default)"
            } else {
                ""
            };
            println!("{}  {}{mark}", bot.name, state(&shell, bot));
        }
        Ok(())
    })
}

/// What the bot's standing thread is doing, in a word or two.
fn state(shell: &ShellSnapshot, bot: &BotSummary) -> String {
    let Some(thread) = bot.standing_thread.and_then(|id| shell.thread(id)) else {
        return "starting".to_owned();
    };
    let status = match thread.status {
        ThreadStatus::Idle | ThreadStatus::Unknown => "idle",
        ThreadStatus::Running => "working",
        ThreadStatus::Waiting => "waiting on you",
    };
    format!("{status}  {}", thread.id)
}
