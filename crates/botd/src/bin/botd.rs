//! `botd`, the daemon: it serves in the foreground, or installs itself as
//! a user service.

use std::process::ExitCode;

use botd::cli::botd::{Cli, Command};
use botd::{serve, service, status};
use clap::Parser;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        None => serve::serve(&cli.config),
        Some(Command::Service(command)) => service::service(&command, &cli.config),
        Some(Command::Status) => status::status(&cli.config),
    }
}
