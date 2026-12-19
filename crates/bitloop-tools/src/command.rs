//! What a command did, and what the model is told of it. Running the
//! command is the caller's: botd runs it in a process group its ledger
//! owns.

use std::fmt::Write as _;
use std::time::Duration;

use crate::files::tail;

/// What the model's command did.
#[derive(Debug, PartialEq, Eq)]
pub struct Ran {
    pub output: String,
    /// `None` when the command was killed.
    pub exit_code: Option<i32>,
    pub timed_out: Option<Duration>,
    pub interrupted: bool,
}

/// What the model is told a command did.
pub fn describe(ran: &Ran) -> (String, bool) {
    let (mut text, cut) = tail(&ran.output);
    if cut {
        text.insert_str(0, "[Output truncated to its last lines]\n");
    }
    let mut is_error = false;
    if let Some(after) = ran.timed_out {
        let _ = write!(
            text,
            "

Command timed out after {} seconds",
            after.as_secs()
        );
        is_error = true;
    } else if ran.interrupted {
        text.push_str("\n\nCommand interrupted");
        is_error = true;
    } else if let Some(code) = ran.exit_code.filter(|c| *c != 0) {
        let _ = write!(text, "\n\nCommand exited with code {code}");
        is_error = true;
    }
    if text.is_empty() {
        text.push_str("(no output)");
    }
    (text, is_error)
}
