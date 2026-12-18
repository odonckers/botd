//! Making a change to a setting, a bot's file or a soul from the command
//! line.
//!
//! With a server running, the change goes to it: the server knows who is
//! asking, from the process the connection comes from, so a bot's agent is
//! held to the bot's `[access]` and every change is a step in `bot log` with
//! its diff. With none running, only the person can be asking, so the change
//! is made on the files, by the same planner the server uses.

use std::path::PathBuf;
use std::process::ExitCode;

use botd_client::domain::{CONFIGURE, ConfigChange, ConfigOutcome};
use botd_client::protocol::Role;
use botd_client::{Client, CommandError, ConnectOptions, Route};
use botd_config::{Location, XdgPaths, bots};
use botd_engine::{AGENT_MARKER, ConfigError, Folder, runs_under_agent};
use botd_server::server_runs;

use crate::exit;

/// How a change ended, as the command reports it.
pub(crate) fn make(paths: &XdgPaths, change: &ConfigChange) -> ExitCode {
    match via_server(paths, change) {
        Some(Ok(outcome)) => report(&outcome),
        Some(Err(CommandError::Server { message, .. })) => refused(&message),
        Some(Err(error)) => refused(&error.to_string()),
        None => match files_allowed(paths) {
            Ok(()) => on_files(paths, change),
            Err(why) => refused(&why),
        },
    }
}

fn refused(message: &str) -> ExitCode {
    eprintln!("bot: {message}");
    ExitCode::from(exit::FAILURE)
}

/// Whether the change may be made on the files: only the person can be
/// asking when no server answers. An agent botd runs is held to its bot's
/// access by the server alone, so one that finds none, or finds one it
/// cannot reach, changes nothing.
///
/// An agent is known by the marker in its environment or in that of a process
/// above it, and a server by the lock it holds and by its runtime record, each
/// looked for where the agent's own environment says and where it does not:
/// under the account's home directory and in `/run/user/<uid>`. An agent that
/// can run a shell can still edit the files directly; this keeps a `bot`
/// command from doing it for it by accident or by a redirected variable.
fn files_allowed(paths: &XdgPaths) -> Result<(), String> {
    if std::env::var_os(AGENT_MARKER).is_some()
        || runs_under_agent(std::process::id().cast_signed())
    {
        return Err(
            "no botd server answered, and a change from an agent is made through the server"
                .to_owned(),
        );
    }
    for places in std::iter::once(paths.clone()).chain(account_paths()) {
        if let Some(pid) = live_server(&places) {
            return Err(format!(
                "a botd server is running (process {pid}) but did not answer on its socket, so \
                 nothing is changed on the files behind it"
            ));
        }
        if server_runs(&places) {
            return Err(
                "a botd server holds the lock on this data directory but did not answer on its \
                 socket, so nothing is changed on the files behind it"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

/// The folders botd uses when the environment names none of its own: under
/// the account's home directory, which the password database says and an
/// environment variable does not, and with the runtime directory the login
/// manager makes.
fn account_paths() -> Vec<XdgPaths> {
    let uid = rustix::process::getuid().as_raw();
    let Some(home) = account_home(uid) else {
        return Vec::new();
    };
    let run = PathBuf::from(format!("/run/user/{uid}"));
    [None, Some(run)]
        .into_iter()
        .filter_map(|run| {
            XdgPaths::resolve(&home, |name| {
                run.as_ref()
                    .filter(|_| name == "XDG_RUNTIME_DIR")
                    .map(|run| run.clone().into_os_string())
            })
            .ok()
        })
        .collect()
}

/// The home directory of `uid` in the password database.
fn account_home(uid: u32) -> Option<PathBuf> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        let home = PathBuf::from(fields.get(5)?);
        (fields.get(2)?.parse::<u32>().ok()? == uid && home.is_absolute()).then_some(home)
    })
}

/// The process the runtime record names, when it is alive.
fn live_server(paths: &XdgPaths) -> Option<i32> {
    let text = std::fs::read_to_string(paths.path(Location::RuntimeRecord)).ok()?;
    let record: serde_json::Value = serde_json::from_str(&text).ok()?;
    let pid = i32::try_from(record.get("pid")?.as_i64()?).ok()?;
    let pid_t = rustix::process::Pid::from_raw(pid)?;
    // A process another user owns is alive too, and answers "not permitted".
    match rustix::process::test_kill_process(pid_t) {
        Ok(()) | Err(rustix::io::Errno::PERM) => Some(pid),
        Err(_) => None,
    }
}

/// Tells what the change did, for a person and for an agent.
fn report(outcome: &ConfigOutcome) -> ExitCode {
    match outcome {
        ConfigOutcome::Changed { diff } => {
            println!("changed:\n{diff}");
        }
        ConfigOutcome::Unchanged => println!("nothing changed: the file already says so"),
        ConfigOutcome::Waiting { decision } => println!(
            "waiting: this change needs the person's yes first, and is decision {decision} in \
             their queue. Go on with other work: you are told what came of it."
        ),
    }
    ExitCode::SUCCESS
}

/// The server's answer, or `None` when no server answers on the socket. A
/// server is never started for a change: with none, the files are the place.
fn via_server(
    paths: &XdgPaths,
    change: &ConfigChange,
) -> Option<Result<ConfigOutcome, CommandError>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime.block_on(async {
        let options = ConnectOptions {
            routes: vec![Route::Socket(paths.path(Location::Socket))],
            autostart: None,
            name: format!("bot {}", env!("CARGO_PKG_VERSION")),
        };
        let client = Client::connect(options).await.ok()?;
        // A bot's agent runs the command, which the server checks against the
        // bot's access; the person's change is made as asked.
        Some(if client.role() == Role::Agent {
            client.command(CONFIGURE, change).await
        } else {
            client.configure(change.clone()).await
        })
    })
}

/// The change made on the files, which only the person can ask for here.
fn on_files(paths: &XdgPaths, change: &ConfigChange) -> ExitCode {
    let loaded = match bots::load(paths) {
        Ok(loaded) => loaded,
        Err(problem) => {
            return refused(&format!("{}: {}", problem.path.display(), problem.reason));
        }
    };
    let folder = Folder::new(
        paths.dir(botd_config::Dir::Config),
        loaded.bots.iter().map(|bot| {
            (
                bot.name.as_str().to_owned(),
                bot.soul.path().map(std::path::Path::to_owned),
            )
        }),
    );
    // Another change may land between the plan and the write; a person's
    // change is planned again on what the file says then.
    let mut made = Err(ConfigError::Unavailable);
    for _ in 0..50 {
        made = folder
            .plan(change)
            .and_then(|planned| planned.make(|| eprintln!("waiting for another change to finish")));
        if !matches!(made, Err(ConfigError::Stale(_))) {
            break;
        }
    }
    match made {
        Ok(made) => {
            if let Some(file) = made.restricted() {
                eprintln!(
                    "{} was readable by other users; it is now readable only by you",
                    file.display()
                );
            }
            report(&made.outcome())
        }
        Err(ConfigError::Usage(message)) => {
            eprintln!("{message}");
            ExitCode::from(exit::USAGE)
        }
        Err(
            ConfigError::Invalid(message)
            | ConfigError::Forbidden(message)
            | ConfigError::Stale(message),
        ) => {
            eprintln!("{message}");
            ExitCode::from(exit::INVALID_CONFIG)
        }
        Err(ConfigError::Unavailable) => refused("botd could not do that now."),
    }
}
