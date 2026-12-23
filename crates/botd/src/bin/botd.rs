//! `botd`: the daemon, which `botd serve` runs in the foreground, and the
//! command line that works with it.

use std::process::ExitCode;

use botd::cli::{Cli, Command};
use botd::{
    agent_session, ask, backup, bots, bridge, capture, config, decisions, devices, help, log,
    memory, paths, project, serve, service, session, soul, status, tasks,
};
use clap::{CommandFactory, Parser};

fn main() -> ExitCode {
    let cli = Cli::parse();
    let socket_only = match &cli.command {
        Command::Devices(args) if args.local_proposal() => Some("devices"),
        Command::PeerDispatch(_) => Some("peer-dispatch"),
        Command::PeerRevoke(_) => Some("peer-revoke"),
        _ => None,
    };
    if let Some(name) = socket_only
        && cli.host.is_some()
    {
        eprintln!("botd: {name} uses the local daemon and cannot take --host");
        return ExitCode::from(botd::exit::USAGE);
    }
    session::choose_host(cli.host, &cli.config);
    let local_only = match &cli.command {
        Command::Config(_) => Some("config"),
        Command::Soul(_) => Some("soul"),
        Command::Paths(_) => Some("paths"),
        Command::Backup(_) => Some("backup"),
        Command::Restore(_) => Some("restore"),
        Command::Bridge(_) => Some("bridge"),
        Command::PeerAdmin(_) => Some("peer-admin"),
        Command::PeerSend(_) => Some("peer-send"),
        Command::Host(_) => Some("host add"),
        Command::Serve(_) => Some("serve"),
        Command::Service(_) => Some("service"),
        Command::Status => Some("status"),
        _ => None,
    };
    if let Some(command) = local_only
        && let Err(code) = session::this_machine_only(command)
    {
        return code;
    }
    match cli.command {
        Command::Serve(args) => serve::serve(&args, &cli.config),
        Command::Service(command) => service::service(&command, &cli.config),
        Command::Status => status::status(&cli.config),
        Command::Bridge(args) => bridge::bridge(&args, &cli.config),
        Command::Config(command) => config::run(command, &cli.config),
        Command::New(args) => session::new(args, &cli.config),
        Command::Ask(args) => ask::ask(args, &cli.config),
        Command::Sessions(args) => ask::sessions(&args, &cli.config),
        Command::Session(command) => agent_session::session(command, &cli.config),
        Command::Paths(args) => paths::paths(&args, &cli.config),
        Command::Bots(args) => bots::list(&args, &cli.config),
        Command::Run(args) => tasks::hand_over(args, &cli.config),
        Command::Capture(args) => capture::capture(&args, &cli.config),
        Command::Tasks(args) => tasks::list(&args, &cli.config),
        Command::Task(args) => tasks::show(args, &cli.config),
        Command::Decide(args) => decisions::decide(args, &cli.config),
        Command::PeerAdmin(command) => botd::peer_admin::run(*command),
        Command::PeerRevoke(args) => botd::peer_admin::revoke_live(&args),
        Command::PeerSend(args) => botd::peer_send::run(&args, &cli.config),
        Command::PeerDispatch(args) => botd::peer_send::dispatch(&args),
        Command::PeerReview { task, status } => decisions::peer_review(task, status, &cli.config),
        Command::Memory(args) => memory::memory(args, &cli.config),
        Command::Log(args) => log::log(*args, &cli.config),
        Command::Backup(args) => backup::backup(&args, &cli.config),
        Command::Restore(args) => backup::restore(&args, &cli.config),
        Command::Project(command) => project::run_command(command, &cli.config),
        Command::Soul(command) => soul::run(command),
        Command::Pair(args) => devices::pair_device(&args, &cli.config),
        Command::Host(command) => devices::host(command, &cli.config),
        Command::Devices(args) => devices::devices(args, &cli.config),
        Command::Help(args) => help::run(&args, Cli::command()),
    }
}
