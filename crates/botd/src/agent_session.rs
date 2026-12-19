//! What a bot's agent does with plain sessions through `botd`: `botd new`,
//! `botd sessions` and `botd session show`, `send` and `stop`. Each is one
//! `agent_command` request to the server, which checks it against the bot's
//! access and may hold it for the person.

use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use botd_client::domain::{
    DecisionId, LIST_SESSIONS, MESSAGE_SESSION, MessageAnswer, MessageSession, READ_SESSION,
    ReadAnswer, ReadSession, START_SESSION, STOP_SESSION, SessionList, SessionStarted,
    StartSession, StopAnswer, StopSession, ThreadId,
};
use botd_client::protocol::Role;
use botd_client::{Client, CommandError};
use clap::{Args, Subcommand};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::log::plain;
use crate::session::{Failed, fail, prompt, run};

#[derive(Subcommand)]
pub enum Command {
    /// Read a session's latest messages. For a bot's agent.
    Show(Show),
    /// Send a message into a session. For a bot's agent.
    Send(Send),
    /// Stop a session's work. For a bot's agent.
    Stop(Stop),
}

#[derive(Args)]
pub struct Show {
    /// The session's id, whole, as `botd sessions` prints it.
    session: ThreadId,
    /// How many messages at most, from 1 to 50.
    #[arg(long, value_name = "N")]
    limit: Option<usize>,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct Send {
    /// The session's id, whole, as `botd sessions` prints it.
    session: ThreadId,
    /// The message. Read from standard input for `-`, or when it is not a
    /// terminal and no words are given.
    text: Vec<String>,
}

#[derive(Args)]
pub struct Stop {
    /// The session's id, whole, as `botd sessions` prints it.
    session: ThreadId,
}

/// Runs the command of `botd` that `tool` names and reads its answer as `T`.
/// A refusal is a failure whose message is the sentence the server gave.
pub(crate) async fn agent_command<T: DeserializeOwned>(
    client: &Client,
    tool: &str,
    call: &impl Serialize,
) -> Result<T, Failed> {
    client
        .command(tool, call)
        .await
        .map_err(|error| match error {
            CommandError::Server { message, .. } => fail(message),
            other => fail(other),
        })
}

/// Says that a call waits for the person's yes, and which decision holds it.
pub(crate) fn print_waiting(decision: DecisionId) {
    println!(
        "waiting: the step needs the person's yes first, and is decision {decision} in their \
         queue. Go on with other work: you are told what came of it."
    );
}

/// `botd new` from a bot's agent: the server opens the session as the bot,
/// if the bot's `sessions` allows it and the person says yes where its
/// `ask_before` says so. The session runs in no wider a mode than the bot.
pub(crate) async fn new(
    client: &Client,
    root: &Path,
    title: Option<String>,
    prompt: Option<String>,
) -> Result<(), Failed> {
    let prompt = prompt
        .ok_or_else(|| fail("give the session its first message, as words or on standard input"))?;
    let call = StartSession {
        project: root.to_string_lossy().into_owned(),
        title,
        prompt,
    };
    match agent_command(client, START_SESSION, &call).await? {
        SessionStarted::Started { thread } => {
            println!("{thread}");
            eprintln!("started a session in {}", root.display());
        }
        SessionStarted::Waiting { decision } => print_waiting(decision),
    }
    Ok(())
}

/// `botd sessions` from a bot's agent: the server lists the plain sessions
/// the bot's `sessions` lets it see, which are all of them or none.
pub(crate) async fn list(client: &Client, json: bool) -> Result<(), Failed> {
    let SessionList { sessions } =
        agent_command(client, LIST_SESSIONS, &serde_json::json!({})).await?;
    if json {
        let json = serde_json::to_string_pretty(&sessions)
            .map_err(|e| fail(format!("writing JSON: {e}")))?;
        println!("{json}");
        return Ok(());
    }
    if sessions.is_empty() {
        eprintln!("no sessions");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    for s in sessions {
        println!(
            "{}  {:>4}  {}  {}",
            s.id,
            crate::time::age(now - s.last_activity_at.0),
            plain(&s.project),
            plain(&s.title)
        );
    }
    Ok(())
}

pub fn session(command: Command, flags: &[String]) -> ExitCode {
    let message = match &command {
        Command::Send(args) => match prompt(&args.text) {
            Ok(Some(text)) => Some(MessageSession {
                session: args.session,
                text,
            }),
            Ok(None) => return fail("give the message, as words or on standard input").0,
            Err(e) => return fail(format!("reading the message: {e}")).0,
        },
        _ => None,
    };
    run(flags, async move |client| {
        if client.role() != Role::Agent {
            return Err(fail(
                "`botd session` is for a bot's agent. Open a session in botui with `botui attach --session \
                 <id>`, or send a message and read the reply with `botd ask -r <id>`",
            ));
        }
        match (command, message) {
            (Command::Show(args), _) => show(&client, &args).await,
            (Command::Send(_), Some(call)) => send(&client, &call).await,
            (Command::Stop(args), _) => stop(&client, args.session).await,
            (Command::Send(_), None) => Ok(()),
        }
    })
}

async fn send(client: &Client, call: &MessageSession) -> Result<(), Failed> {
    match agent_command(client, MESSAGE_SESSION, call).await? {
        MessageAnswer::Queued => println!("queued"),
        MessageAnswer::Waiting { decision } => print_waiting(decision),
    }
    Ok(())
}

async fn stop(client: &Client, session: ThreadId) -> Result<(), Failed> {
    match agent_command(client, STOP_SESSION, &StopSession { session }).await? {
        StopAnswer::Stopped => println!("stopped"),
        StopAnswer::NothingToStop => println!("nothing to stop"),
        StopAnswer::Waiting { decision } => print_waiting(decision),
    }
    Ok(())
}

async fn show(client: &Client, args: &Show) -> Result<(), Failed> {
    let call = ReadSession {
        session: args.session,
        limit: args.limit,
    };
    let answer: ReadAnswer = agent_command(client, READ_SESSION, &call).await?;
    let read = match answer {
        ReadAnswer::Read(read) => read,
        ReadAnswer::Waiting { decision } => {
            print_waiting(decision);
            return Ok(());
        }
    };
    if args.json {
        let json = serde_json::to_string_pretty(&ReadAnswer::Read(read))
            .map_err(|e| fail(format!("writing JSON: {e}")))?;
        println!("{json}");
        return Ok(());
    }
    let s = &read.session;
    println!("{}  {}", s.id, plain(&s.title));
    println!("project {}", plain(&s.project));
    let ended = s
        .last_outcome
        .map_or(String::new(), |o| format!(", last turn {}", o.as_str()));
    let archived = if s.archived { ", archived" } else { "" };
    println!("{}{ended}{archived}", s.state.as_str());
    if read.omitted > 0 {
        println!("({} earlier messages left out)", read.omitted);
    }
    for message in &read.messages {
        let cut = if message.truncated { " [cut]" } else { "" };
        println!(
            "\n{}{cut}:\n{}",
            message.role.as_str(),
            plain_lines(&message.text)
        );
    }
    Ok(())
}

/// Text with its control characters shown as spaces, except line breaks.
fn plain_lines(text: &str) -> String {
    text.lines().map(plain).collect::<Vec<_>>().join("\n")
}
