//! What the TUI tells its terminal: the tab's name and status under Rex,
//! and the command that brings the tab back after a restart. This module
//! works out what to say from the model; the runtime says it, through the
//! `rex` executable and two escape sequences (OSC 7501 program status and
//! OSC 7577 program resume). No Rex code is linked.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use botd_client::domain::{DecisionKind, RequestDetails, ThreadId};
use botd_client::protocol::{ShellSnapshot, ThreadStatus};

use crate::model::{Data, Model};
use crate::side::{self, Queued};
use std::fmt::Write as _;

/// The `app` every status record carries.
const APP: &str = "bot";
/// The longest `title` and `msg` OSC 7501 takes, decoded.
const TITLE_MAX: usize = 192;
const MSG_MAX: usize = 2048;

/// What the terminal should know about the screen right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The tab's name: the bot or session on screen.
    pub tab: Option<String>,
    /// The command that opens this screen again.
    pub resume: Option<Vec<String>>,
    /// OSC 7501 report bodies: the thread on screen, then one child per
    /// item of the decision queue.
    pub status: Vec<String>,
}

/// What the terminal should know for the model and mirror as they are.
pub fn wanted(model: &Model, data: &Data) -> Wanted {
    let Some(shell) = data.shell() else {
        return Wanted::default();
    };
    let Some(id) = model.thread() else {
        return Wanted::default();
    };
    let bot = shell.bots.iter().find(|b| b.standing_thread == Some(id));
    let thread = shell.thread(id);
    let tab = bot
        .map(|b| b.name.clone())
        .or_else(|| thread.map(|t| t.title.clone()));
    let resume = Some(attach(shell, id));
    let mut status = Vec::new();
    if let Some(thread) = thread {
        status.push(report(
            &root_state(shell, id, thread.status),
            None,
            tab.as_deref(),
            None,
        ));
    }
    for queued in side::queue(Some(shell)) {
        let (id, kind) = match queued {
            Queued::Request(d) => (
                d.request.to_string(),
                match d.details {
                    RequestDetails::Approval { .. } => Some("permission"),
                    RequestDetails::Question { .. } => Some("question"),
                },
            ),
            Queued::Agent(d) => (
                d.decision.to_string(),
                match d.kind {
                    DecisionKind::Question => Some("question"),
                    DecisionKind::Approval { .. } => Some("permission"),
                    DecisionKind::Attention { .. } => None,
                },
            ),
        };
        let mut state = "state=blocked".to_owned();
        if let Some(kind) = kind {
            state.push_str(":kind=");
            state.push_str(kind);
        }
        let title = shell.thread(queued.thread()).map(|t| t.title.as_str());
        status.push(report(
            &state,
            Some(&format!("decision/{}", id.replace('-', ""))),
            title,
            Some(&queued.label(shell)),
        ));
    }
    Wanted {
        tab,
        resume,
        status,
    }
}

/// The command that opens thread `id`: `bot attach <bot>` for a bot's own
/// thread, else `bot attach --thread <id>`.
pub fn attach(shell: &ShellSnapshot, id: ThreadId) -> Vec<String> {
    match shell.bots.iter().find(|b| b.standing_thread == Some(id)) {
        Some(bot) => vec!["bot".into(), "attach".into(), bot.name.clone()],
        None => vec![
            "bot".into(),
            "attach".into(),
            "--thread".into(),
            id.to_string(),
        ],
    }
}

/// The root record's state for the thread on screen.
fn root_state(shell: &ShellSnapshot, id: ThreadId, status: ThreadStatus) -> String {
    match status {
        ThreadStatus::Running => "state=working".to_owned(),
        ThreadStatus::Waiting => {
            let kind = side::queue(Some(shell))
                .into_iter()
                .find(|q| q.thread() == id)
                .and_then(|q| match q {
                    Queued::Request(d) => Some(match d.details {
                        RequestDetails::Approval { .. } => "permission",
                        RequestDetails::Question { .. } => "question",
                    }),
                    Queued::Agent(d) => match d.kind {
                        DecisionKind::Question => Some("question"),
                        DecisionKind::Approval { .. } => Some("permission"),
                        DecisionKind::Attention { .. } => None,
                    },
                });
            kind.map_or_else(
                || "state=blocked".to_owned(),
                |kind| format!("state=blocked:kind={kind}"),
            )
        }
        ThreadStatus::Idle | ThreadStatus::Unknown => "state=idle".to_owned(),
    }
}

/// One OSC 7501 report body.
fn report(state: &str, id: Option<&str>, title: Option<&str>, msg: Option<&str>) -> String {
    let mut body = state.to_owned();
    if let Some(id) = id {
        body.push_str(":id=");
        body.push_str(id);
    }
    body.push_str(":app=");
    body.push_str(APP);
    if let Some(title) = title.map(|t| line(t, TITLE_MAX)).filter(|t| !t.is_empty()) {
        body.push_str(":title=");
        body.push_str(&STANDARD.encode(title));
    }
    if let Some(msg) = msg.map(|m| line(m, MSG_MAX)).filter(|m| !m.is_empty()) {
        body.push_str(":msg=");
        body.push_str(&STANDARD.encode(msg));
    }
    body
}

/// `text` as one line without control characters, cut to `max` bytes on a
/// character boundary.
fn line(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = if c.is_control() { ' ' } else { c };
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out.trim().to_owned()
}

/// The body of an OSC 7577 resume report for `argv`, signed with `token`.
pub fn resume_report(pid: u32, time: u64, argv: Option<&[String]>, token: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let mut body = format!("pid={pid}:time={time}");
    match argv {
        Some(argv) => {
            body.push_str(":argv=");
            let words: Vec<String> = argv.iter().map(|w| STANDARD.encode(w)).collect();
            body.push_str(&words.join(","));
        }
        None => body.push_str(":clear=1"),
    }
    let mac = Sha256::digest(format!("{body}:{token}"));
    let hex = mac.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    });
    format!("{body}:mac={hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resume_report_matches_the_specifications_example() {
        // The Program Resume Protocol's overview example, signed with the
        // token its `mac` section uses.
        let argv = [
            "nvim",
            "-S",
            "/home/user/.local/state/nvim/sessions/8f2c1d.vim",
        ]
        .map(str::to_owned);
        assert_eq!(
            resume_report(74877, 1_795_543_200, Some(&argv), "dummy-token-replace-me"),
            "pid=74877:time=1795543200:argv=bnZpbQ==,LVM=,L2hvbWUvdXNlci8ubG9jYWwvc3RhdGUvbnZpbS9zZXNzaW9ucy84ZjJjMWQudmlt:mac=9dbb99bfb856749a87563839d7ce9062818d78cf25909db93f309e0cd3b1909b"
        );
    }

    #[test]
    fn a_status_line_has_no_control_characters_and_fits() {
        assert_eq!(line("a\nb\tc", 10), "a b c");
        assert_eq!(line("ééé", 5), "éé");
    }
}
