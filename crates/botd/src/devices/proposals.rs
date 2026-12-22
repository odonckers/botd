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

pub(super) fn execute(command: Command, flags: &[String]) -> ExitCode {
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
            Command::Propose { .. } => unreachable!(),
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
