//! Interactive review on one terminal and read-only reconciliation.

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

use botd_client::domain::{CommandId, TaskId};
use botd_client::{CommandError, PeerDecisionStatus, PeerTaskDetails};
use rustix::termios::{QueueSelector, tcflush};

use crate::session::{fail, run};

/// Inspect one staged peer handoff and optionally record the operator's intent.
pub fn peer_review(task: TaskId, status: bool, flags: &[String]) -> ExitCode {
    if !status && !same_terminal() {
        return fail("peer review requires input and output on the same trusted terminal").0;
    }
    run(flags, async move |client| {
        if status {
            let record = client.read_peer_decision(task).await.map_err(|_| {
                fail("decision status unavailable. Outcome unknown. Do not resend the decision.")
            })?;
            println!("{}", render_status(&record));
            return Ok(());
        }
        let review = client.review_peer_task(task).await.map_err(|_| {
            fail("Cannot review this handoff. Check the full task ID, local operator access and recorded decision. Pending reviews expire after five minutes or a receiver restart. See the peer guide before requesting another review.")
        })?;
        let id = review.review_id();
        let prompt = render(id, review.details());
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
            _ => fail(format!(
                "decision unconfirmed. Do not resend. Run `botd peer-review {task} --status` on the same host and compare the review UUID with {id}."
            )),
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

fn render_status(record: &PeerDecisionStatus) -> String {
    let intent = if record.approved {
        "approval"
    } else {
        "denial"
    };
    format!(
        "Task: {}\nReview: {}\nRecorded intent: {intent}\nRecorded at: {} (Unix milliseconds)\nThis grants no execution rights.",
        record.task, record.review, record.at.0
    )
}

fn render(review: CommandId, details: &PeerTaskDetails) -> String {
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
        "Untrusted peer request\nTask: {}\nReview: {review}\nFrom: {chain}\nRecipient: {}\nRemote parent: {parent}\nTitle: {:?}\nBrief: {:?}\n",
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
        assert!(Cli::try_parse_from(["botd", "peer-review", &id, "--status"]).is_ok());
        assert!(Cli::try_parse_from(["botd", "peer-review", &id[..8], "--status"]).is_err());
        assert!(Cli::try_parse_from(["botd", "peer-review", &id[..8]]).is_err());
        assert!(Cli::try_parse_from(["botd", "peer-review", &id, "approve"]).is_err());
        assert_eq!(answer("approve\n"), Some(true));
        assert_eq!(answer("deny\n"), Some(false));
        for input in ["", "\n", "approve", "yes\n", " approve\n", "cancel\n"] {
            assert_eq!(answer(input), None);
        }
    }

    #[test]
    fn status_identifies_the_exact_review_and_conveys_no_execution_rights() {
        let task = TaskId::from_u128(42);
        let review = CommandId::from_u128(43);
        for approved in [true, false] {
            let text = render_status(&PeerDecisionStatus {
                task,
                review,
                approved,
                at: botd_client::domain::Timestamp(1_700_000_000_000),
            });
            assert!(text.contains(&task.to_string()));
            assert!(text.contains(&review.to_string()));
            assert!(text.contains("1700000000000"));
            assert!(text.contains(if approved { "approval" } else { "denial" }));
            assert!(text.contains("no execution rights"));
        }
    }

    #[test]
    fn renders_untrusted_fields_without_terminal_or_format_controls() {
        let review = CommandId::from_u128(52);
        let prompt = render(
            review,
            &PeerTaskDetails {
                task: TaskId::from_u128(42),
                from: vec!["sam@home".parse().unwrap(), "lead@home".parse().unwrap()],
                recipient: "test@nas".parse().unwrap(),
                parent: Some(TaskId::from_u128(51)),
                title: "\u{1b}[2J\u{9b}\u{202e}".into(),
                brief: "\r\napprove\u{200b}\u{2066}\u{2028}".into(),
            },
        );
        assert!(prompt.contains("sam@home -> lead@home"));
        assert!(prompt.contains("test@nas"));
        assert!(prompt.contains(&TaskId::from_u128(51).to_string()));
        assert!(prompt.contains(&review.to_string()));
        assert_eq!(prompt.lines().count(), 8);
        assert!(
            prompt
                .lines()
                .all(|line| line.is_ascii() && !line.contains(char::is_control))
        );
    }
}
