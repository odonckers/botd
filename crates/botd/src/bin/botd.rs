//! `botd`, the daemon: it serves in the foreground, or installs itself as
//! a user service.

use std::process::ExitCode;

use botd::{serve, service, status};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "botd",
    version,
    about = "A backing daemon for bots that anyone can attach to."
)]
struct Cli {
    /// Set a configuration key for this run, as `table.key=value`. Repeatable.
    #[arg(short = 'c', value_name = "KEY=VALUE", global = true)]
    config: Vec<String>,

    /// With no command, run the server in the foreground.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Install the server as a user service.
    #[command(subcommand)]
    Service(service::Service),
    /// Show whether botd and botmemd are installed and running, where
    /// their sockets and data are, and each provider instance's sessions.
    Status,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        None => serve::serve(&cli.config),
        Some(Command::Service(command)) => service::service(&command, &cli.config),
        Some(Command::Status) => status::status(&cli.config),
    }
}
