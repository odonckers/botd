//! `botd project`, which changes what the server holds about a project.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use botd_client::command_id;
use botd_client::domain::ProjectCommand;
use botd_client::protocol::CommandOutcome;
use clap::{Args, Subcommand};

use crate::session::{fail, project_folder, run, shell};

#[derive(Subcommand)]
pub enum Command {
    /// Let sessions in the project load its own agent configuration: its
    /// Claude Code settings, their hooks and its `.mcp.json` servers.
    Trust(Folder),
    /// Take trust back: sessions in the project run without its own agent
    /// configuration again.
    Untrust(Folder),
}

#[derive(Args)]
pub struct Folder {
    /// The project folder. Defaults to the git repository around the
    /// current directory, or the directory itself.
    path: Option<PathBuf>,
}

pub fn run_command(command: Command, flags: &[String]) -> ExitCode {
    let (folder, project_command) = match command {
        Command::Trust(folder) => (folder, ProjectCommand::Trust),
        Command::Untrust(folder) => (folder, ProjectCommand::Untrust),
    };
    let root = match project_folder(folder.path.as_deref()) {
        Ok(root) => root,
        Err(e) => return fail(e).0,
    };
    run(flags, async move |client| {
        let shell = shell(&client).await?;
        let project = shell
            .projects
            .iter()
            .find(|p| Path::new(&p.root) == root)
            .ok_or_else(|| {
                fail(format!(
                    "{} is not a project on this server; start a session there with `botd new` first",
                    root.display()
                ))
            })?;
        let trust = matches!(project_command, ProjectCommand::Trust);
        let outcome = client
            .project_command(project.id, command_id(), project_command)
            .await;
        let changed = match outcome {
            Ok(CommandOutcome::Accepted { events, .. }) => events > 0,
            Ok(CommandOutcome::Rejected { rejection }) => {
                return Err(fail(format!(
                    "changing trust in {} was refused: {rejection}",
                    root.display()
                )));
            }
            Err(e) => {
                return Err(fail(format!("changing trust in {}: {e}", root.display())));
            }
        };
        let root = root.display();
        println!(
            "{}",
            match (trust, changed) {
                (true, true) => format!(
                    "trusted {root}: from their next turn, its sessions load its Claude Code settings, hooks, MCP servers and CLAUDE.md"
                ),
                (true, false) => format!("{root} was already trusted"),
                (false, true) => format!(
                    "stopped trusting {root}: from their next turn, its sessions run without its Claude Code settings, hooks, MCP servers and CLAUDE.md"
                ),
                (false, false) => format!("{root} was not trusted"),
            }
        );
        Ok(())
    })
}
