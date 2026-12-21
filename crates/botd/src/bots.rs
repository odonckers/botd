//! `botd bots`.

use std::process::ExitCode;

use botd_client::protocol::{BotSummary, ShellSnapshot, ThreadStatus};
use clap::Args;

use crate::session::{fail, run, shell};

#[derive(Args)]
pub struct Bots {
    /// Print JSON, for scripts.
    #[arg(long)]
    json: bool,
}

pub fn list(args: &Bots, flags: &[String]) -> ExitCode {
    run(flags, async move |client| {
        if !client.management_shell() {
            let entries = client.session_contacts(None).await.map_err(fail)?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&entries).map_err(fail)?);
            } else {
                for entry in entries {
                    println!("{}", entry.name);
                }
            }
            return Ok(());
        }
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
        let default = client.describe_server().await.map_err(fail)?.default_bot;
        for bot in &shell.bots {
            let mark = if default.as_deref() == Some(bot.name.as_str()) {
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
