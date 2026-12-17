//! `botmemd`, the memory server that ships with botd: it serves in the
//! foreground, or installs itself as a user service.

use std::process::ExitCode;

use botd::{exit, serve, service};
use botmemd::{Daemon, Layout, Settings, StartError};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "botmemd",
    version,
    about = "The memory server that ships with botd: each memory a Markdown file."
)]
struct Cli {
    /// Set a configuration key for this run, as `table.key=value`. Repeatable.
    #[arg(short = 'c', value_name = "KEY=VALUE", global = true)]
    config: Vec<String>,

    /// With no command, run the memory server in the foreground.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Install or remove botmemd's user service.
    #[command(subcommand)]
    Service(service::MemoryService),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        None => run(&cli.config),
        Some(Command::Service(command)) => service::memory_service(&command),
    }
}

/// Serves on botmemd's socket until SIGINT or SIGTERM.
fn run(flags: &[String]) -> ExitCode {
    let (paths, effective) = match serve::load("botmemd", flags) {
        Ok(loaded) => loaded,
        Err(code) => return code,
    };
    let layout = Layout::new(&paths);
    let settings = Settings::from(&effective.config.botmemd);
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("botmemd: starting the async runtime: {e}");
            return ExitCode::from(exit::FAILURE);
        }
    };
    runtime.block_on(async {
        let daemon = match Daemon::start(&layout, settings) {
            Ok(daemon) => daemon,
            Err(e @ StartError::AlreadyRunning { .. }) => {
                eprintln!("botmemd: {e}");
                return ExitCode::from(exit::ALREADY_RUNNING);
            }
            Err(e) => {
                eprintln!("botmemd: {e}");
                return ExitCode::from(exit::FAILURE);
            }
        };
        eprintln!("botmemd: serving on {}", daemon.socket().display());
        daemon.run(serve::shutdown()).await;
        ExitCode::SUCCESS
    })
}
