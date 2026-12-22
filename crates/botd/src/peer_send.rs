//! Explicit local owner dispatch. A confirmation is not an execution grant.
use std::path::PathBuf;
use std::process::ExitCode;

use crate::{peer_admin, serve, session::fail};
use botd_client::domain::CommandId;
use botd_server::links::sender::Sender;

#[derive(clap::Args)]
pub struct Send {
    /// Private owner directory with sender profile, credentials and outbox.
    directory: PathBuf,
    /// Full command UUID. Reuse this ID to reconcile an uncertain receipt.
    command: CommandId,
}

pub fn run(args: &Send, flags: &[String]) -> ExitCode {
    execute(args, flags).unwrap_or_else(|code| code)
}

fn execute(args: &Send, flags: &[String]) -> Result<ExitCode, ExitCode> {
    peer_admin::require_owner()?;
    let paths = serve::paths("botd")?;
    let config = serve::load_in("botd", &paths, flags)?.config;
    let sender = Sender::open(&args.directory, args.command, &paths, &config).map_err(|_| {
        fail("Cannot open this handoff. Check the profile, owner, bot, grants and command.").0
    })?;
    if let Some(task) = sender
        .confirmed()
        .map_err(|_| fail("Cannot verify the local receipt.").0)?
    {
        println!("Cached task: {task}");
        return Ok(ExitCode::SUCCESS);
    }
    peer_admin::confirm("send", &sender.review()).map_err(|error| fail(error).0)?;
    let current = serve::load_in("botd", &paths, flags)?.config;
    let runtime = tokio::runtime::Runtime::new().map_err(|_| fail("Cannot start the sender.").0)?;
    let task = runtime.block_on(sender.send(&paths, &current)).map_err(|_| {
        fail(format!("Receipt unconfirmed. Keep the outbox and reuse command {} to reconcile. Do not use a new ID.", args.command)).0
    })?;
    println!("Task: {task}");
    Ok(ExitCode::SUCCESS)
}
