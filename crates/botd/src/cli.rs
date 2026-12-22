//! The command line of `botd`, as a clap definition.
//!
//! It lives here, not in the binary, so that the tests can render every
//! command into its manual page from the same definition the binary parses.

use clap::{Parser, Subcommand};

use crate::{
    agent_session, ask, backup, bots, bridge, capture, config, decisions, devices, help, log,
    memory, paths, project, service, session, soul, tasks,
};

/// Every command this package installs, each the root of its subcommands.
pub fn commands() -> [clap::Command; 1] {
    use clap::CommandFactory;
    [Cli::command()]
}

/// `botd`, the daemon and its command line.
#[derive(Parser)]
#[command(
    name = "botd",
    version,
    about = "A backing daemon for bots that anyone can attach to.",
    disable_help_subcommand = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Set a configuration key for this run, as `table.key=value`. Repeatable.
    #[arg(short = 'c', value_name = "KEY=VALUE", global = true)]
    pub config: Vec<String>,

    /// Connect to this host from `[hosts]` in config.toml instead of the
    /// default one.
    #[arg(long, value_name = "NAME", global = true)]
    pub host: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Run the server in the foreground.
    Serve(crate::serve::Serve),
    /// Install the server as a user service.
    #[command(subcommand)]
    Service(service::Service),
    /// Show whether botd is installed and running, where its socket and
    /// data are, which memory server it uses and whether that answers,
    /// and each profile's sessions.
    Status,
    /// Read, change and check configuration.
    #[command(subcommand)]
    Config(config::Command),
    /// Start a session on a project and print its id.
    New(session::New),
    /// Ask a quick question, as a session of its own.
    Ask(ask::Ask),
    /// List sessions, newest first.
    Sessions(ask::Sessions),
    /// Read, message and stop a plain session. For a bot's agent.
    #[command(subcommand)]
    Session(agent_session::Command),
    /// List the bots and what each is doing.
    Bots(bots::Bots),
    /// Hand a bot work. It files the work as a task and starts threads for it.
    Run(tasks::Run),
    /// Hand a bot a thought. It files the thought as a note, a subtask or a
    /// task.
    Capture(capture::Capture),
    /// List the tasks, as a tree.
    Tasks(tasks::Tasks),
    /// Read one task in full, or cancel it.
    Task(tasks::Task),
    /// List the decisions waiting on you, or answer one.
    Decide(decisions::Decide),
    /// Manage local peer identities and inbound access while the receiver is offline.
    #[command(subcommand)]
    PeerAdmin(Box<crate::peer_admin::Command>),
    /// Revoke an exact enrollment and its grants on the running local receiver.
    /// Confirm on a trusted terminal. Keep the receiver isolated after an uncertain result.
    PeerRevoke(Box<crate::peer_admin::Live>),
    /// Review one local handoff and deliver it or recover its saved receipt.
    PeerSend(crate::peer_send::Send),
    /// Review a child handoff through the running local daemon on a trusted terminal.
    /// Reuse the same two IDs to reconcile an uncertain delivery.
    PeerDispatch(crate::peer_send::Dispatch),
    /// Review one queued peer task by full ID on a trusted terminal.
    /// Recording approval or denial grants no execution rights.
    PeerReview {
        /// Full task UUID supplied by the receiving daemon.
        task: botd_client::domain::TaskId,
        /// Read your recorded decision without prompting. Compare the review UUID
        /// with the one shown before deciding. An error leaves the outcome unknown.
        #[arg(long)]
        status: bool,
    },
    /// See and fix what a bot remembers.
    Memory(memory::MemoryArgs),
    /// Read what botd did, step by step: prompts, replies, tool calls,
    /// waits for the model, decisions and refusals.
    Log(Box<log::LogArgs>),
    /// Copy the database and its attachments into a new folder.
    Backup(backup::Backup),
    /// Restore a backup into an empty database.
    Restore(backup::Restore),
    /// Show where botd's files are on this machine.
    Paths(paths::Paths),
    /// Trust a project, or take trust back.
    #[command(subcommand)]
    Project(project::Command),
    /// Read or change a bot's soul.
    #[command(subcommand)]
    Soul(soul::Command),
    /// Copy standard input and output to this machine's daemon. A client on
    /// another machine runs it over SSH, as a host's bridge route.
    Bridge(bridge::Bridge),
    /// Make a one-time code that pairs a device with the daemon over TCP,
    /// and print it with a QR code.
    Pair(devices::Pair),
    /// Pair this machine with a daemon over TCP and add it to `[hosts]`.
    #[command(subcommand)]
    Host(devices::HostCommand),
    /// List the devices paired over TCP, or revoke one.
    Devices(devices::Devices),
    /// Explain a command. `--agent` prints the reference an agent reads.
    Help(help::Help),
}
