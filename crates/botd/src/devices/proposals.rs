//! Guest proposals are a private inbox. Submission never starts a task.
use std::fmt::Write as _;
use std::io::{self, Read};
use std::process::ExitCode;

use botd_client::domain::{BotId, CommandId, DeviceName};
use botd_client::{Client, CommandError};
use uuid::Uuid;

use crate::session::{Failed, fail, run};

#[derive(clap::Subcommand)]
pub(super) enum Command {
    /// Reserve one guest proposal slot on this daemon. Print the slot as JSON.
    GrantProposal {
        /// New independent UUID, version 4 or 7. Give this privately to the guest.
        #[arg(long, value_name = "UUID")]
        command: CommandId,
        /// Paired guest device name.
        #[arg(long)]
        device: DeviceName,
        /// Independently verified guest person UUID.
        #[arg(long, value_name = "UUID")]
        person: Uuid,
        /// Eligible bot in the guest's directory.
        #[arg(long, value_name = "UUID")]
        bot: BotId,
    },
    /// Print one local proposal as JSON. Treat the prompt as untrusted text.
    ReadProposal {
        /// Command UUID from the original proposal grant.
        #[arg(long, value_name = "UUID")]
        command: CommandId,
    },
    /// Review a submitted prompt and approve one local text run on a trusted terminal.
    RunProposal {
        /// Command UUID from the original proposal grant.
        #[arg(long, value_name = "UUID")]
        command: CommandId,
        /// Exact model configured on the dedicated local worker.
        #[arg(long, value_name = "NAME")]
        model: String,
    },
    /// Review an answer and allow the original guest to read it.
    ReleaseProposal {
        /// Command UUID from the original proposal grant.
        #[arg(long, value_name = "UUID")]
        command: CommandId,
    },
    /// As a paired guest, read the released answer as JSON.
    ProposalAnswer {
        /// Command UUID from the original proposal grant.
        #[arg(long, value_name = "UUID")]
        command: CommandId,
        /// Bot UUID named in the grant.
        #[arg(long, value_name = "UUID")]
        bot: BotId,
    },
    /// Close one local proposal slot and print its retained history as JSON.
    RevokeProposal {
        /// Command UUID from the original proposal grant.
        #[arg(long, value_name = "UUID")]
        command: CommandId,
    },
    /// As a paired guest, submit up to 4096 UTF-8 bytes from stdin.
    /// Prints a JSON acknowledgement. This starts no work.
    Propose {
        /// Reserved proposal UUID. Retries must preserve every input byte.
        #[arg(long, value_name = "UUID")]
        command: CommandId,
        /// Bot UUID named in the grant.
        #[arg(long, value_name = "UUID")]
        bot: BotId,
    },
}

fn prompt(input: impl Read) -> io::Result<String> {
    let mut text = String::new();
    input.take(4097).read_to_string(&mut text)?;
    if text.len() > 4096
        || text.trim().is_empty()
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(text)
}

// JSON escapes C0 controls. Also quote DEL, C1 and Unicode format characters
// while preserving the original prompt exactly for a JSON reader.
fn safe_json(value: &impl serde::Serialize) -> serde_json::Result<String> {
    let mut output = String::new();
    for unit in serde_json::to_string(value)?.encode_utf16() {
        if (32..=126).contains(&unit) {
            output.push(char::from_u32(u32::from(unit)).unwrap());
        } else {
            write!(output, "\\u{unit:04x}").unwrap();
        }
    }
    Ok(output)
}

fn proposal_error(error: &CommandError) -> Failed {
    match error {
        CommandError::OutcomeUnknown => fail(
            "proposal outcome unknown. Keep the original command UUID and inputs to reconcile.",
        ),
        CommandError::NotConnected => fail("no live connection. Nothing sent."),
        _ => fail("proposal refused. Check the device, identity, bot, command and current access."),
    }
}

fn review(command: CommandId, model: Option<String>) -> ExitCode {
    crate::peer_admin::local_operator(async move |client: Client| {
        let pending = match model {
            Some(name) => client.review_proposal_run(command, name).await,
            None => client.review_proposal_release(command).await,
        }
        .map_err(|error| proposal_error(&error))?;
        let record =
            safe_json(pending.reviewed()).map_err(|_| fail("could not encode proposal"))?;
        let (verb, warning) = match pending.requested_model() {
            Some(model) => (
                "run",
                format!(
                    "Model: {}\nSend the prompt once to the local inference service. Verify it is isolated and suitable for this data. The answer stays private pending release.",
                    safe_json(&model).map_err(|_| fail("could not encode model"))?
                ),
            ),
            None => (
                "release",
                String::from(
                    "Allow the original guest device to read this answer. Revocation cannot retract delivered text.",
                ),
            ),
        };
        let details = format!("Untrusted proposal data\n{record}\n{warning}");
        let action = format!("{verb} {command}");
        tokio::task::spawn_blocking(move || crate::peer_admin::confirm(&action, &details))
            .await
            .map_err(|_| fail("confirmation interrupted. Nothing sent."))?
            .map_err(fail)?;
        let proposal = pending.confirm().await.map_err(|error| match error {
            CommandError::OutcomeUnknown => fail(format!(
                "Outcome unknown. Inspect `botd devices read-proposal --command {command}`. \
                 Do not repeat a run. Another attempt requires a fresh proposal."
            )),
            other => proposal_error(&other),
        })?;
        if proposal
            .run
            .as_ref()
            .is_some_and(|run| run.answer.is_none())
        {
            return Err(fail(
                "Text run finished without an answer. Inspect the record before requesting another proposal.",
            ));
        }
        println!(
            "{}",
            safe_json(&proposal).map_err(|_| fail("could not encode proposal"))?
        );
        Ok(())
    })
}

pub(super) fn execute(command: Command, flags: &[String]) -> ExitCode {
    match command {
        Command::RunProposal { command, model } => return review(command, Some(model)),
        Command::ReleaseProposal { command } => return review(command, None),
        Command::ProposalAnswer { command, bot } => {
            return run(flags, async move |client| {
                let answer = client
                    .read_proposal_answer(command, bot)
                    .await
                    .map_err(|error| proposal_error(&error))?;
                let result = serde_json::json!({"command":command,"bot":bot,"answer":answer});
                println!(
                    "{}",
                    safe_json(&result).map_err(|_| fail("could not encode answer"))?
                );
                Ok(())
            });
        }
        _ => {}
    }
    if let Command::Propose { command, bot } = command {
        let Ok(text) = prompt(io::stdin().lock()) else {
            return fail("expected 1 to 4096 UTF-8 bytes on stdin. Only line feeds and tabs are allowed as controls.").0;
        };
        return run(flags, async move |client| {
            client
                .propose_task(command, bot, text)
                .await
                .map_err(|error| proposal_error(&error))?;
            println!("{}", serde_json::json!({"command":command}));
            Ok(())
        });
    }
    if let Err(code) = crate::peer_admin::require_owner() {
        return code;
    }
    crate::peer_admin::local_socket(async move |client: Client| {
        let proposal = match command {
            Command::GrantProposal {
                command,
                device,
                person,
                bot,
            } => client.grant_proposal(command, device, person, bot).await,
            Command::ReadProposal { command } => client.read_proposal(command).await,
            Command::RevokeProposal { command } => client.revoke_proposal(command).await,
            Command::Propose { .. }
            | Command::RunProposal { .. }
            | Command::ReleaseProposal { .. }
            | Command::ProposalAnswer { .. } => unreachable!(),
        }
        .map_err(|error| proposal_error(&error))?;
        println!(
            "{}",
            safe_json(&proposal).map_err(|_| fail("could not encode proposal"))?
        );
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_operations_are_local_and_need_explicit_inputs() {
        use crate::cli::{Cli, Command as RootCommand};
        use clap::Parser as _;
        let id = "01915e26-a122-7110-a234-222222222222";
        for (action, extra, local) in [
            ("run-proposal", vec!["--model", "worker"], true),
            ("release-proposal", vec![], true),
            ("proposal-answer", vec!["--bot", id], false),
        ] {
            let mut args = vec!["botd", "devices", action, "--command", id];
            if !extra.is_empty() {
                assert!(Cli::try_parse_from(&args).is_err());
            }
            args.extend(extra);
            let RootCommand::Devices(devices) = Cli::try_parse_from(&args).unwrap().command else {
                panic!()
            };
            assert_eq!(devices.local_proposal(), local);
            args.push("--yes");
            assert!(Cli::try_parse_from(&args).is_err());
        }
    }

    #[test]
    fn stdin_is_byte_bounded_without_truncation_or_normalization() {
        let full = "é".repeat(2048);
        assert_eq!(prompt(full.as_bytes()).unwrap(), full);
        assert!(prompt(format!("{full}x").as_bytes()).is_err());
        assert_eq!(prompt(b" x\t\n".as_slice()).unwrap(), " x\t\n");
        for invalid in [b"".as_slice(), b" \t\n", b"\xff", b"x\x1b", b"x\r"] {
            assert!(prompt(invalid).is_err());
        }
    }

    #[test]
    fn terminal_safe_json_preserves_unicode_and_controls() {
        let value = "a\u{1b}[2J\u{7f}\u{9b}\u{202e}\u{2069}🦀\n";
        let encoded = safe_json(&value).unwrap();
        assert!(encoded.bytes().all(|b| (32..=126).contains(&b)));
        assert_eq!(serde_json::from_str::<String>(&encoded).unwrap(), value);
    }
}
