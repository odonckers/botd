//! `botd capture`: handing a bot a thought, which it files.

use std::process::ExitCode;

use botd_client::domain::{BotName, CommandId};
use botd_client::{NewCapture, command_id};
use clap::Args;

use crate::session::{fail, management, retried, run};
use crate::tasks;

#[derive(Args)]
pub struct Capture {
    /// The bot to hand the thought to. Defaults to the bot `[bots] default`
    /// names.
    #[arg(long, value_name = "NAME")]
    bot: Option<String>,
    /// Where a task made from the thought runs: the title of a project, or a
    /// path to a folder. A value with a `/` in it, or that starts with `.` or
    /// `~`, is a path. A thought names no project unless this says which.
    #[arg(long, value_name = "NAME OR PATH")]
    project: Option<String>,
    /// The id the thought is stored under. A thought sent again under the
    /// same id is stored once, so a command that did not say whether it
    /// worked can be run again with the id it printed.
    #[arg(long, value_name = "ID")]
    command_id: Option<CommandId>,
    /// The thought, in your own words. `-`, or nothing on a command line
    /// whose input is not a terminal, reads it from standard input.
    thought: Vec<String>,
}

/// `botd capture`: stores the thought with a bot and prints the capture's id.
pub fn capture(args: &Capture, flags: &[String]) -> ExitCode {
    let text = match crate::session::prompt(&args.thought) {
        Ok(Some(text)) => text,
        Ok(None) => return fail("no thought: give it as words or on standard input").0,
        Err(e) => return fail(format!("reading the thought: {e}")).0,
    };
    let bot = match args.bot.as_deref().map(BotName::new).transpose() {
        Ok(bot) => bot,
        Err(e) => return fail(format!("the bot's name: {e}")).0,
    };
    let project = match args.project.as_deref().map(|p| tasks::selector(Some(p))) {
        Some(Err(e)) => return fail(e).0,
        Some(Ok(project)) => Some(project),
        None => None,
    };
    run(flags, async move |client| {
        let id = args.command_id.unwrap_or_else(command_id);
        let new = NewCapture { text, bot, project };
        let (capture, owner) = retried("storing the thought", id, async || {
            client.capture(id, new.clone()).await
        })
        .await?;
        println!("{capture}");
        let shell = management(&client).await?;
        let name = shell.bot(owner).map_or("the bot", |b| b.name.as_str());
        eprintln!("{name} took the thought");
        Ok(())
    })
}
