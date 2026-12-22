//! Explicit local owner dispatch. A confirmation is not an execution grant.
use std::path::PathBuf;
use std::process::ExitCode;

use crate::{peer_admin, serve, session::fail};
use botd_client::domain::{CommandId, TaskId};
use botd_client::{Client, CommandError, PeerSend};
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
    /// Request another review of an already confirmed receiver task. Never enqueue work.
    #[arg(long, value_name = "TASK")]
    restage: Option<TaskId>,
}

/// Use only the already running local daemon. Ignore default hosts, custom
/// routes and autostart so the owner reviews work on this machine.
pub fn dispatch(args: &Dispatch) -> ExitCode {
    peer_admin::local_operator(async move |client| dispatch_once(args, client).await)
}

async fn dispatch_once(args: &Dispatch, client: Client) -> Result<(), crate::session::Failed> {
    let Dispatch {
        parent,
        command,
        restage,
    } = *args;
    let review = if let Some(task) = restage {
        client.review_peer_restage(parent,command,task).await.map_err(|_| {
            fail("Review refresh unavailable. Check the open parent, confirmed task, original command and current grants.")
        })?
    } else {
        match client.review_peer_send(parent, command).await.map_err(|_| {
        fail("cannot verify the dispatch. Check the sender, open parent and original command ID.")
    })? {
        PeerSend::Confirmed(task) => {
            println!("Cached task: {task}");
            return Ok(());
        }
        PeerSend::Review(review) => review,
    }
    };
    // Keep each line of the untrusted summary visibly separate from our prompt.
    let summary = review
        .summary()
        .lines()
        .map(|line| format!("  | {line:?}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (verb, notice) = if restage.is_some() {
        (
            "restage",
            "Request review of existing work only. No task will be created. Verify availability on the receiver.",
        )
    } else {
        (
            "send",
            "Sending queues work only. It grants no execution rights.",
        )
    };
    let details = format!(
        "Parent: {parent}\nCommand: {command}\nReview: {}\nProposed handoff (quoted):\n{summary}\n{notice}",
        review.review_id()
    );
    tokio::task::spawn_blocking(move || peer_admin::confirm(verb, &details))
        .await
        .map_err(|_| fail("review interrupted. Nothing sent."))?
        .map_err(fail)?;
    let task = review.send().await.map_err(|error| match error {
        CommandError::NotConnected => fail("connection changed. Nothing sent."),
        _ if restage.is_some() => fail("Review request unconfirmed. Check the receiver. Do not submit a new command."),
        _ => fail(format!("Receipt unconfirmed. Reconcile with `botd peer-dispatch {parent} {command}` while the parent is open. Do not use new IDs.")),
    })?;
    if restage.is_some() {
        println!("Review request sent for {task}. Check availability on the receiver.");
    } else {
        println!("Task: {task}");
    }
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
        let task = "00000000-0000-0000-0000-000000000003";
        assert!(
            Cli::try_parse_from(["botd", "peer-dispatch", parent, command, "--restage", task])
                .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "botd",
                "peer-dispatch",
                parent,
                command,
                "--restage",
                &task[..8]
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "botd",
                "peer-dispatch",
                parent,
                command,
                "--restage",
                task,
                "restage"
            ])
            .is_err()
        );
        assert!(Cli::try_parse_from(["botd", "peer-dispatch", &parent[..8], command]).is_err());
        assert!(Cli::try_parse_from(["botd", "peer-dispatch", parent, &command[..8]]).is_err());
        assert!(Cli::try_parse_from(["botd", "peer-dispatch", parent, command, "send"]).is_err());
    }
}
