//! `bot`, the command line and terminal client of a botd daemon.

use std::process::ExitCode;

use botd::cli::bot::{Cli, Command};
use botd::{
    agent_session, ask, backup, bots, bridge, capture, config, decisions, devices, help, log,
    memory, paths, project, session, soul, tasks,
};
use clap::{CommandFactory, Parser};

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
