//! The command lines of `bot`, `botd` and `botmemd`, as clap definitions.
//!
//! They live here, not in the binaries, so that the tests can render every
//! command into its manual page from the same definitions the binaries parse.

/// Every command this package installs, each the root of its subcommands.
pub fn commands() -> [clap::Command; 3] {
    use clap::CommandFactory;
    [
        bot::Cli::command(),
        botd::Cli::command(),
        botmemd::Cli::command(),
    ]
}

/// `bot`, the command line and terminal client of a botd daemon.
pub mod bot {
    use clap::{Parser, Subcommand};

    use crate::{
        agent_session, ask, backup, bots, bridge, capture, config, decisions, devices, help, log,
        memory, paths, project, session, soul, tasks,
    };

    #[derive(Parser)]
    #[command(
        name = "bot",
        version,
        about = "Attach to a botd daemon and work with its bots and sessions.",
        disable_help_subcommand = true
    )]
    pub struct Cli {
        /// Set a configuration key for this run, as `table.key=value`. Repeatable.
        #[arg(short = 'c', value_name = "KEY=VALUE", global = true)]
        pub config: Vec<String>,

        /// Connect to this host from `[hosts]` in config.toml instead of the
        /// default one.
        #[arg(long, value_name = "NAME", global = true)]
        pub host: Option<String>,

        /// With no command, open the TUI on the default bot.
        #[command(subcommand)]
        pub command: Option<Command>,
    }

    #[derive(Subcommand)]
    pub enum Command {
        /// Read, change and check configuration.
        #[command(subcommand)]
        Config(config::Command),
        /// Start a session on a project and print its id.
        New(session::New),
        /// Open the TUI on a bot, a session or a thread.
        Attach(session::Attach),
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
}

/// `botd`, the daemon.
pub mod botd {
    use clap::{Parser, Subcommand};

    use crate::service;

    #[derive(Parser)]
    #[command(
        name = "botd",
        version,
        about = "A backing daemon for bots that anyone can attach to."
    )]
    pub struct Cli {
        /// Set a configuration key for this run, as `table.key=value`. Repeatable.
        #[arg(short = 'c', value_name = "KEY=VALUE", global = true)]
        pub config: Vec<String>,

        /// With no command, run the server in the foreground.
        #[command(subcommand)]
        pub command: Option<Command>,
    }

    #[derive(Subcommand)]
    pub enum Command {
        /// Install the server as a user service.
        #[command(subcommand)]
        Service(service::Service),
        /// Show whether botd and botmemd are installed and running, where
        /// their sockets and data are, and each profile's sessions.
        Status,
    }
}

/// `botmemd`, the memory server that ships with botd.
pub mod botmemd {
    use clap::{Parser, Subcommand};

    use crate::service;

    #[derive(Parser)]
    #[command(
        name = "botmemd",
        version,
        about = "The memory server that ships with botd: each memory a Markdown file."
    )]
    pub struct Cli {
        /// Set a configuration key for this run, as `table.key=value`. Repeatable.
        #[arg(short = 'c', value_name = "KEY=VALUE", global = true)]
        pub config: Vec<String>,

        /// With no command, run the memory server in the foreground.
        #[command(subcommand)]
        pub command: Option<Command>,
    }

    #[derive(Subcommand)]
    pub enum Command {
        /// Install or remove botmemd's user service.
        #[command(subcommand)]
        Service(service::MemoryService),
    }
}
