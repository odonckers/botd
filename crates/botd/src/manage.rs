//! `bot session`: a bot's agent reads, messages and stops a plain session.

use std::process::ExitCode;

use botd_client::domain::{
    MESSAGE_SESSION, MessageSession, READ_SESSION, ReadSession, STOP_SESSION, SessionRead,
    StopSession, ThreadId,
};
use botd_client::protocol::Role;
use botd_client::{Client, CommandError};
use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::Value;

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
    /// The session's id, whole, as `bot sessions` prints it.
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
    /// The session's id, whole, as `bot sessions` prints it.
    session: ThreadId,
    /// The message. Read from standard input when it is not a terminal and
    /// no words are given.
    text: Vec<String>,
}

#[derive(Args)]
pub struct Stop {
    /// The session's id, whole, as `bot sessions` prints it.
    session: ThreadId,
}

pub fn session(command: Command, flags: &[String]) -> ExitCode {
    let text = match &command {
        Command::Send(args) => match prompt(&args.text) {
            Ok(Some(text)) => Some(text),
            Ok(None) => return fail("give the message, as words or on standard input").0,
            Err(e) => return fail(format!("reading the message: {e}")).0,
        },
        _ => None,
    };
    run(flags, async move |client| {
        if client.role() != Role::Agent {
            return Err(fail(
                "`bot session` is for a bot's agent. Open a session with `bot attach --session \
                 <id>`, or send a message and read the reply with `bot ask -r <id>`",
            ));
        }
        match command {
            Command::Show(args) => show(&client, &args).await,
            Command::Send(args) => {
                let text = text.unwrap_or_default();
                let call = MessageSession {
                    session: args.session,
                    text,
                };
                if let Some(answer) = call_tool(&client, MESSAGE_SESSION, &call).await? {
                    let _ = answer;
                    println!("queued");
                }
                Ok(())
            }
            Command::Stop(args) => {
                let call = StopSession {
                    session: args.session,
                };
                if let Some(answer) = call_tool(&client, STOP_SESSION, &call).await? {
                    let stopped = answer["stopped"].as_bool().unwrap_or(false);
                    println!(
                        "{}",
                        if stopped {
                            "stopped"
                        } else {
                            "nothing to stop"
                        }
                    );
                }
                Ok(())
            }
        }
    })
}

async fn show(client: &Client, args: &Show) -> Result<(), Failed> {
    let call = ReadSession {
        session: args.session,
        limit: args.limit,
    };
    let Some(answer) = call_tool(client, READ_SESSION, &call).await? else {
        return Ok(());
    };
    if args.json {
        println!("{answer:#}");
        return Ok(());
    }
    let read: SessionRead = serde_json::from_value(answer)
        .map_err(|e| fail(format!("the answer does not fit: {e}")))?;
    let s = &read.session;
    println!("{}  {}", s.id, plain(&s.title));
    println!("project {}", plain(&s.project));
    let state = serde_json::to_value(s.state).unwrap_or_default();
    let ended = s
        .last_outcome
        .as_deref()
        .map_or(String::new(), |o| format!(", last turn {o}"));
    let archived = if s.archived { ", archived" } else { "" };
    println!("{}{ended}{archived}", state.as_str().unwrap_or("idle"));
    if read.omitted > 0 {
        println!("({} earlier messages left out)", read.omitted);
    }
    for message in &read.messages {
        let role = serde_json::to_value(message.role).unwrap_or_default();
        let cut = if message.truncated { " [cut]" } else { "" };
        println!(
            "\n{}{cut}:\n{}",
            role.as_str().unwrap_or("?"),
            plain_lines(&message.text)
        );
    }
    Ok(())
}

/// Text with its control characters shown as spaces, except line breaks.
fn plain_lines(text: &str) -> String {
    text.lines().map(plain).collect::<Vec<_>>().join("\n")
}

/// Runs the command of `bot` that `tool` names. `None` when the call waits
/// for the person's yes, which it has said.
async fn call_tool(
    client: &Client,
    tool: &str,
    call: &impl Serialize,
) -> Result<Option<Value>, Failed> {
    let answer: Value = match client.command(tool, call).await {
        Ok(answer) => answer,
        Err(CommandError::Server { message, .. }) => return Err(fail(message)),
        Err(e) => return Err(fail(e)),
    };
    if answer["waiting"].as_bool() == Some(true) {
        println!(
            "waiting: the step needs the person's yes first, and is decision {} in their queue. \
             Go on with other work: you are told what came of it.",
            answer["decision"].as_str().unwrap_or("?")
        );
        return Ok(None);
    }
    Ok(Some(answer))
}
