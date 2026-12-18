//! Making a change to a setting, a bot's file or a soul from the command
//! line.
//!
//! With a server running, the change goes to it: the server knows who is
//! asking, from the process the connection comes from, so a bot's agent is
//! held to the bot's `[access]` and every change is a step in `bot log` with
//! its diff. With none running, only the person can be asking, so the change
//! is made on the files, as `bot config set` always did.

use std::process::ExitCode;

use botd_client::domain::{BotName, ConfigChange, ConfigFile, ConfigOutcome};
use botd_client::{Client, CommandError, ConnectOptions};
use botd_config::value::Name;
use botd_config::{Change, Error, FileKind, Location, XdgPaths, bots, diff};

use crate::exit;

/// The variable botd sets in the environment of an agent it runs for a bot.
const AGENT_TOKEN: &str = "BOTD_TOOL_TOKEN";

/// How a change ended, as the command reports it.
pub(crate) fn make(paths: &XdgPaths, change: &ConfigChange) -> ExitCode {
    match via_server(paths, change) {
        Some(Ok(outcome)) => report(&outcome),
        Some(Err(CommandError::Server { message, .. })) => refused(&message),
        Some(Err(error)) => refused(&error.to_string()),
        // An agent of a bot is held to its bot's access by the server, and
        // only the server can tell it from the person: with none answering,
        // the change is not made rather than made on the files unchecked.
        None if std::env::var_os(AGENT_TOKEN).is_some() => refused(
            "no botd server answered, and a change from an agent is made through the server",
        ),
        None => on_files(paths, change),
    }
}

fn refused(message: &str) -> ExitCode {
    eprintln!("bot: {message}");
    ExitCode::from(exit::FAILURE)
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
            socket: paths.path(Location::Socket),
            autostart: None,
            name: format!("bot {}", env!("CARGO_PKG_VERSION")),
        };
        let client = Client::connect(options).await.ok()?;
        Some(client.configure(change.clone()).await)
    })
}

/// The change made on the files, which only the person can ask for here.
fn on_files(paths: &XdgPaths, change: &ConfigChange) -> ExitCode {
    let made: Result<(ConfigOutcome, Option<std::path::PathBuf>), Failure> = match change {
        ConfigChange::Set { file, key, value } => keyed(
            paths,
            file,
            &Change::Set {
                key: key.clone(),
                value: value.clone(),
            },
        ),
        ConfigChange::Unset { file, key } => {
            keyed(paths, file, &Change::Unset { key: key.clone() })
        }
        ConfigChange::Soul { bot, text } => soul(paths, bot, text)
            .map(|outcome| (outcome, None))
            .map_err(Failure::Plain),
    };
    match made {
        Ok((outcome, restricted)) => {
            if let Some(file) = restricted {
                eprintln!(
                    "{} was readable by other users; it is now readable only by you",
                    file.display()
                );
            }
            report(&outcome)
        }
        Err(Failure::Plain(message)) => refused(&message),
        Err(Failure::Config(error)) => {
            eprintln!("{error}");
            ExitCode::from(crate::config::exit_for(&error))
        }
    }
}

/// Why a change on the files was not made.
enum Failure {
    /// The change or a file is not valid, or could not be written.
    Config(Error),
    Plain(String),
}

fn keyed(
    paths: &XdgPaths,
    file: &ConfigFile,
    change: &Change,
) -> Result<(ConfigOutcome, Option<std::path::PathBuf>), Failure> {
    let (kind, path) = match file {
        ConfigFile::Settings => (FileKind::Config, paths.path(Location::ConfigFile)),
        ConfigFile::Bot { name } => {
            let name = Name::new(name.as_str()).map_err(Failure::Plain)?;
            (FileKind::Bot, paths.bot_file(&name))
        }
        ConfigFile::Profile { name } => {
            let name = Name::new(name).map_err(Failure::Plain)?;
            (FileKind::Profile, paths.profile_file(&name))
        }
    };
    if kind != FileKind::Config && !path.is_file() {
        return Err(Failure::Plain(format!(
            "there is no file {}",
            path.display()
        )));
    }
    let applied = botd_config::apply(kind, &path, change, || {
        eprintln!("waiting for another change to finish");
    })
    .map_err(Failure::Config)?;
    let restricted = applied.restricted.then_some(path);
    Ok((
        outcome(&applied.before, &applied.after, applied.secret),
        restricted,
    ))
}

fn soul(paths: &XdgPaths, bot: &BotName, text: &str) -> Result<ConfigOutcome, String> {
    let loaded = bots::load(paths)
        .map_err(|problem| format!("{}: {}", problem.path.display(), problem.reason))?;
    let declared = loaded
        .bots
        .iter()
        .find(|b| b.name.as_str() == bot.as_str())
        .ok_or_else(|| format!("there is no bot called {bot}"))?;
    let path = declared
        .soul
        .path()
        .ok_or_else(|| format!("{bot} has no soul: its `soul` key is empty"))?;
    let (before, after) =
        botd_config::replace_text(path, text, || {}).map_err(|e| e.to_string())?;
    Ok(outcome(&before, &after, false))
}

fn outcome(before: &str, after: &str, secret: bool) -> ConfigOutcome {
    if before == after {
        ConfigOutcome::Unchanged
    } else if secret {
        ConfigOutcome::Changed {
            diff: "(the value is a secret and is not shown)\n".to_owned(),
        }
    } else {
        ConfigOutcome::Changed {
            diff: diff::unified(before, after),
        }
    }
}
