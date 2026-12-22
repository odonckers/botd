//! Interactive review on one terminal. No flags or piped answers.

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use botd_client::domain::TaskId;
use botd_client::{CommandError, PeerTaskDetails};
use rustix::termios::{QueueSelector, tcflush};

use crate::session::{fail, run};

/// Inspect one staged peer handoff and optionally record the operator's intent.
pub fn peer_review(task: TaskId, flags: &[String]) -> ExitCode {
    if !same_terminal() {
        return fail("peer review requires input and output on the same trusted terminal").0;
    }
    run(flags, async move |client| {
        let review = client.review_peer_task(task).await.map_err(|_| {
            fail("cannot review this handoff. Check the full task ID, local operator access and pending state.")
        })?;
        let prompt = render(review.details());
        let choice = tokio::task::spawn_blocking(move || ask(&prompt))
            .await
            .map_err(|_| fail("review interrupted. No decision sent."))?
            .map_err(|_| fail("terminal error. No decision sent."))?;
        let Some(approve) = choice else {
            println!("Cancelled. No decision sent.");
            return Ok(());
        };
        review.decide(approve).await.map_err(|error| match error {
            CommandError::NotConnected => fail("connection changed. No decision sent."),
            _ => fail("decision unconfirmed. Check the daemon's recorded state before taking further action."),
        })?;
        let decision = if approve { "approval" } else { "denial" };
        println!("Recorded {decision} for {task}. No work started.");
        Ok(())
    })
}

fn same_terminal() -> bool {
    let input = io::stdin();
    let output = io::stdout();
    input.is_terminal()
        && output.is_terminal()
        && matches!((rustix::fs::fstat(input), rustix::fs::fstat(output)), (Ok(a), Ok(b)) if a.st_rdev == b.st_rdev)
}

fn render(details: &PeerTaskDetails) -> String {
    // Typed UUIDs and addresses are ASCII by construction. Quote the text
    // fields so even bidi overrides, line breaks and escape sequences are visible.
    let chain = details
        .from
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" -> ");
    let parent = details
        .parent
        .map_or_else(|| "none".into(), |id| id.to_string());
    format!(
        "Untrusted peer request\nTask: {}\nFrom: {chain}\nRecipient: {}\nRemote parent: {parent}\nTitle: {:?}\nBrief: {:?}\n",
        details.task, details.recipient, details.title, details.brief
    )
}

fn ask(prompt: &str) -> io::Result<Option<bool>> {
    let mut out = io::stdout().lock();
    out.write_all(prompt.as_bytes())?;
    out.flush()?;
    tcflush(io::stdin(), QueueSelector::IFlush)?;
    write!(
        out,
        "Record intent only. This grants no execution rights.\nType approve or deny, or press Enter to cancel: "
    )?;
    out.flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(answer(&line))
}

fn answer(line: &str) -> Option<bool> {
    match line {
        "approve\n" => Some(true),
        "deny\n" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    #[test]
    fn requires_a_full_id_and_an_explicit_interactive_answer() {
        let id = TaskId::from_u128(42).to_string();
        assert!(Cli::try_parse_from(["botd", "peer-review", &id]).is_ok());
        assert!(Cli::try_parse_from(["botd", "peer-review", &id[..8]]).is_err());
        assert!(Cli::try_parse_from(["botd", "peer-review", &id, "approve"]).is_err());
        assert_eq!(answer("approve\n"), Some(true));
        assert_eq!(answer("deny\n"), Some(false));
        for input in ["", "\n", "approve", "yes\n", " approve\n", "cancel\n"] {
            assert_eq!(answer(input), None);
        }
    }

    #[test]
    fn renders_untrusted_fields_without_terminal_or_format_controls() {
        let prompt = render(&PeerTaskDetails {
            task: TaskId::from_u128(42),
            from: vec!["sam@home".parse().unwrap(), "lead@home".parse().unwrap()],
            recipient: "test@nas".parse().unwrap(),
            parent: Some(TaskId::from_u128(51)),
            title: "\u{1b}[2J\u{9b}\u{202e}".into(),
            brief: "\r\napprove\u{200b}\u{2066}\u{2028}".into(),
        });
        assert!(prompt.contains("sam@home -> lead@home"));
        assert!(prompt.contains("test@nas"));
        assert!(prompt.contains(&TaskId::from_u128(51).to_string()));
        assert_eq!(prompt.lines().count(), 7);
        assert!(
            prompt
                .lines()
                .all(|line| line.is_ascii() && !line.contains(char::is_control))
        );
    }
}
