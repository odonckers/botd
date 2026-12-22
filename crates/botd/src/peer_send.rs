//! Explicit local owner dispatch. A confirmation is not an execution grant.
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::ExitCode;

use crate::{peer_admin, serve, session::fail};
use botd_client::domain::{CommandId, TaskId};
use botd_client::{Client, CommandError, ConnectOptions, PeerSend, Route};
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

#[derive(clap::Args)]
pub struct Dispatch {
    /// Full UUID of an open local task.
    parent: TaskId,
    /// Stable command UUID for this handoff.
    command: CommandId,
}

/// Use only the already running local daemon. Ignore default hosts, custom
/// routes and autostart so the owner reviews work on this machine.
pub fn dispatch(args: &Dispatch) -> ExitCode {
    if let Err(code) = peer_admin::require_owner() {
        return code;
    }
    let input = io::stdin();
    let output = io::stdout();
    if !input.is_terminal()
        || !output.is_terminal()
        || !matches!((rustix::fs::fstat(input), rustix::fs::fstat(output)), (Ok(a), Ok(b)) if a.st_rdev == b.st_rdev)
    {
        return fail("peer dispatch requires input and output on the same trusted terminal").0;
    }
    let paths = match serve::paths("botd") {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    let options = ConnectOptions {
        routes: vec![Route::Socket(paths.path(botd_config::Location::Socket))],
        name: format!("botd {}", env!("CARGO_PKG_VERSION")),
        autostart: None,
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return fail("cannot start the dispatch client").0;
    };
    match runtime.block_on(dispatch_once(args, options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => error.0,
    }
}

async fn dispatch_once(
    args: &Dispatch,
    options: ConnectOptions,
) -> Result<(), crate::session::Failed> {
    let Dispatch { parent, command } = *args;
    let client = Client::connect(options)
        .await
        .map_err(|_| fail("cannot connect to the running local daemon"))?;
    let review = match client.review_peer_send(parent, command).await.map_err(|_| {
        fail("cannot verify the dispatch. Check the sender, open parent and original command ID.")
    })? {
        PeerSend::Confirmed(task) => {
            println!("Cached task: {task}");
            return Ok(());
        }
        PeerSend::Review(review) => review,
    };
    // Keep each line of the untrusted summary visibly separate from our prompt.
    let summary = review
        .summary()
        .lines()
        .map(|line| format!("  | {line:?}"))
        .collect::<Vec<_>>()
        .join("\n");
    let details = format!(
        "Parent: {parent}\nCommand: {command}\nReview: {}\nProposed handoff (quoted):\n{summary}\nSending queues work only. It grants no execution rights.",
        review.review_id()
    );
    tokio::task::spawn_blocking(move || peer_admin::confirm("send", &details))
        .await
        .map_err(|_| fail("review interrupted. Nothing sent."))?
        .map_err(fail)?;
    let task = review.send().await.map_err(|error| match error {
        CommandError::NotConnected => fail("connection changed. Nothing sent."),
        _ => fail(format!("Receipt unconfirmed. Reconcile with `botd peer-dispatch {parent} {command}` while the parent is open. Do not use new IDs.")),
    })?;
    println!("Task: {task}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::cli::Cli;
    use clap::Parser as _;

    #[test]
    fn dispatch_requires_two_full_ids_and_no_inline_approval() {
        let parent = "00000000-0000-0000-0000-000000000001";
        let command = "00000000-0000-0000-0000-000000000002";
        assert!(Cli::try_parse_from(["botd", "peer-dispatch", parent, command]).is_ok());
        assert!(Cli::try_parse_from(["botd", "peer-dispatch", &parent[..8], command]).is_err());
        assert!(Cli::try_parse_from(["botd", "peer-dispatch", parent, &command[..8]]).is_err());
        assert!(Cli::try_parse_from(["botd", "peer-dispatch", parent, command, "send"]).is_err());
    }
}
