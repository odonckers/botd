//! `bot`, the command line and terminal client of a botd daemon.

use std::process::ExitCode;

use botd::{
    agent_session, ask, backup, bots, bridge, capture, config, decisions, devices, help, log,
    memory, paths, project, session, soul, tasks,
};
use clap::{CommandFactory, Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "bot",
    version,
    about = "Attach to a botd daemon and work with its bots and sessions.",
    disable_help_subcommand = true
)]
struct Cli {
    /// Set a configuration key for this run, as `table.key=value`. Repeatable.
    #[arg(short = 'c', value_name = "KEY=VALUE", global = true)]
    config: Vec<String>,

    /// Connect to this host from `[hosts]` in config.toml instead of the
    /// default one.
    #[arg(long, value_name = "NAME", global = true)]
    host: Option<String>,

    /// With no command, open the TUI on the default bot.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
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

fn main() -> ExitCode {
    let cli = Cli::parse();
    session::choose_host(cli.host, &cli.config);
    let local_only = match &cli.command {
        Some(Command::Config(_)) => Some("config"),
        Some(Command::Soul(_)) => Some("soul"),
        Some(Command::Paths(_)) => Some("paths"),
        Some(Command::Backup(_)) => Some("backup"),
        Some(Command::Restore(_)) => Some("restore"),
        Some(Command::Bridge(_)) => Some("bridge"),
        Some(Command::Host(_)) => Some("host add"),
        _ => None,
    };
    if let Some(command) = local_only
        && let Err(code) = session::this_machine_only(command)
    {
        return code;
    }
    match cli.command {
        None => session::tui(&cli.config),
        Some(Command::Bridge(args)) => bridge::bridge(&args, &cli.config),
        Some(Command::Config(command)) => config::run(command, &cli.config),
        Some(Command::New(args)) => session::new(args, &cli.config),
        Some(Command::Attach(args)) => session::attach(args, &cli.config),
        Some(Command::Ask(args)) => ask::ask(args, &cli.config),
        Some(Command::Sessions(args)) => ask::sessions(&args, &cli.config),
        Some(Command::Session(command)) => agent_session::session(command, &cli.config),
        Some(Command::Paths(args)) => paths::paths(&args, &cli.config),
        Some(Command::Bots(args)) => bots::list(&args, &cli.config),
        Some(Command::Run(args)) => tasks::hand_over(args, &cli.config),
        Some(Command::Capture(args)) => capture::capture(&args, &cli.config),
        Some(Command::Tasks(args)) => tasks::list(&args, &cli.config),
        Some(Command::Task(args)) => tasks::show(args, &cli.config),
        Some(Command::Decide(args)) => decisions::decide(args, &cli.config),
        Some(Command::Memory(args)) => memory::memory(args, &cli.config),
        Some(Command::Log(args)) => log::log(*args, &cli.config),
        Some(Command::Backup(args)) => backup::backup(&args, &cli.config),
        Some(Command::Restore(args)) => backup::restore(&args, &cli.config),
        Some(Command::Project(command)) => project::run_command(command, &cli.config),
        Some(Command::Soul(command)) => soul::run(command),
        Some(Command::Pair(args)) => devices::pair_device(&args, &cli.config),
        Some(Command::Host(command)) => devices::host(command, &cli.config),
        Some(Command::Devices(args)) => devices::devices(args, &cli.config),
        Some(Command::Help(args)) => help::run(&args, Cli::command()),
    }
}
