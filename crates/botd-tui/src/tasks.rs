//! What the task pane shows: a card for each task, with the tree of
//! threads working on it.
//!
//! Bots and their tasks are not on the wire yet, so a session stands in as
//! its own one task, and the subagents its agent started stand in as the
//! threads under it. Only this module reads the mirrors for that; the pane,
//! the task menu and the details draw what it returns.

use botd_client::domain::{
    FileChangeKind, Item, ItemContent, ItemId, ItemResult, ItemStatus, PermissionMode,
    ProviderContent, Thread, ThreadId,
};
use botd_client::protocol::{ThreadStatus, ThreadSummary};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::model::{Data, Model};
use crate::theme::{self, bold, dim};
use crate::transcript;

/// The frames of a working task's spinner.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// The tool names Claude Code gives the call that starts a subagent.
const AGENT_TOOLS: [&str; 2] = ["Task", "Agent"];

/// Where a task or thread stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Working,
    /// Waits on the user's answer.
    Waiting,
    Idle,
    Done,
    Failed,
}

impl State {
    /// The mark before a task or thread: the spinner's frame `spin` while
    /// it works.
    pub fn mark(self, spin: u8) -> (&'static str, Style) {
        match self {
            Self::Working => (SPINNER[usize::from(spin) % SPINNER.len()], theme::working()),
            Self::Waiting => ("!", theme::attention()),
            Self::Idle => ("○", dim()),
            Self::Done => ("✓", theme::ok()),
            Self::Failed => ("✗", theme::error()),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting on you",
            Self::Idle => "idle",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    fn of_thread(summary: &ThreadSummary) -> Self {
        match summary.status {
            _ if summary.open_decisions > 0 => Self::Waiting,
            ThreadStatus::Running => Self::Working,
            ThreadStatus::Waiting => Self::Waiting,
            ThreadStatus::Idle | ThreadStatus::Unknown => Self::Idle,
        }
    }

    const fn of_item(status: ItemStatus) -> Self {
        match status {
            ItemStatus::InProgress => Self::Working,
            ItemStatus::Completed => Self::Done,
            ItemStatus::Failed => Self::Failed,
            ItemStatus::Interrupted => Self::Idle,
        }
    }
}

/// Which task a card shows. A session is its own task until bots hand
/// out tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CardId {
    Session(ThreadId),
}

impl CardId {
    /// The thread the task's chat is in.
    pub const fn chat(self) -> ThreadId {
        match self {
            Self::Session(thread) => thread,
        }
    }
}

/// What a row of the thread tree opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A thread botd runs, opened in the main pane.
    Thread(ThreadId),
    /// A subagent the agent of `thread` started, seen in its details.
    Agent { thread: ThreadId, item: ItemId },
}

/// One thread under a task, and the threads it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub target: Target,
    pub title: String,
    pub state: State,
    pub children: Vec<Self>,
}

impl Node {
    /// The node and every node under it, depth first, each with its
    /// depth and whether it is the last of its siblings at each level.
    pub fn walk(&self) -> Vec<(Vec<bool>, &Self)> {
        let mut out = Vec::new();
        walk(self, &mut Vec::new(), &mut out);
        out
    }
}

fn walk<'a>(node: &'a Node, path: &mut Vec<bool>, out: &mut Vec<(Vec<bool>, &'a Node)>) {
    out.push((path.clone(), node));
    let last = node.children.len().saturating_sub(1);
    for (n, child) in node.children.iter().enumerate() {
        path.push(n == last);
        walk(child, path, out);
        path.pop();
    }
}

/// The tree drawing before a node at `path`: `├ ` or `└ ` under its
/// parent, after a `│ ` or blank for each ancestor.
pub fn branch(path: &[bool]) -> String {
    let Some((last, above)) = path.split_last() else {
        return String::new();
    };
    let mut out: String = above
        .iter()
        .map(|done| if *done { "  " } else { "│ " })
        .collect();
    out.push_str(if *last { "└ " } else { "├ " });
    out
}

/// One task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub id: CardId,
    pub title: String,
    pub state: State,
    /// What it is doing now, in a line.
    pub doing: String,
    pub root: Node,
}

/// The tasks of what is on screen.
pub fn cards(model: &Model, data: &Data) -> Vec<Card> {
    let Some(id) = model.thread() else {
        return Vec::new();
    };
    let Some(summary) = data.shell().and_then(|s| s.thread(id)) else {
        return Vec::new();
    };
    let thread = data.mirror(model).and_then(|m| m.stream.thread());
    let state = State::of_thread(summary);
    let children = thread.map_or_else(Vec::new, |t| agents(id, t));
    vec![Card {
        id: CardId::Session(id),
        title: summary.title.clone(),
        state,
        doing: doing(state, thread),
        root: Node {
            target: Target::Thread(id),
            title: "conversation".to_owned(),
            state,
            children,
        },
    }]
}

/// Whether anything on screen in the pane is working, so its spinner
/// needs frames.
pub fn working(cards: &[Card]) -> bool {
    cards
        .iter()
        .any(|c| c.root.walk().iter().any(|(_, n)| n.state == State::Working))
}

fn agents(thread: ThreadId, transcript: &Thread) -> Vec<Node> {
    transcript
        .items()
        .iter()
        .filter_map(|item| {
            let input = agent_input(item)?;
            Some(Node {
                target: Target::Agent {
                    thread,
                    item: item.id(),
                },
                title: agent_title(input),
                state: State::of_item(item.status()),
                children: Vec::new(),
            })
        })
        .collect()
}

pub fn agent_input(item: &Item) -> Option<&serde_json::Value> {
    match item.content() {
        ItemContent::Provider(ProviderContent::Tool { name, input })
            if AGENT_TOOLS.contains(&name.as_str()) =>
        {
            Some(input)
        }
        _ => None,
    }
}

pub fn agent_title(input: &serde_json::Value) -> String {
    ["description", "subagent_type"]
        .iter()
        .find_map(|k| input.get(*k).and_then(|v| v.as_str()))
        .map_or_else(|| "subagent".to_owned(), str::to_owned)
}

/// The latest thing the agent is doing, or where the task stands.
fn doing(state: State, thread: Option<&Thread>) -> String {
    if state == State::Waiting {
        return "waits on your answer".to_owned();
    }
    let open = thread.and_then(|t| t.items().iter().rev().find(|i| i.status().is_open()));
    match (state, open) {
        (State::Working, Some(item)) => item_line(item),
        (State::Working, None) => "thinking".to_owned(),
        _ => state.label().to_owned(),
    }
}

/// An item in a line, as the task pane says what is happening.
fn item_line(item: &Item) -> String {
    match item.content() {
        ItemContent::UserMessage(_) => "reading your message".to_owned(),
        ItemContent::Provider(content) => match content {
            ProviderContent::AssistantMessage { .. } => "writing".to_owned(),
            ProviderContent::Reasoning { .. } => "thinking".to_owned(),
            ProviderContent::Plan { .. } => "planning".to_owned(),
            ProviderContent::Command { command } => format!("$ {}", first_line(command)),
            ProviderContent::FileChange { files } => files
                .first()
                .map_or_else(|| "editing".to_owned(), |f| format!("editing {}", f.path)),
            ProviderContent::Tool { name, input } => match agent_input(item) {
                Some(input) => format!("agent: {}", agent_title(input)),
                None => format!("{name} {}", transcript::input_summary(input)),
            },
        },
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

/// The card with `id`, if it is still on screen.
pub fn card(model: &Model, data: &Data, id: CardId) -> Option<Card> {
    cards(model, data).into_iter().find(|c| c.id == id)
}

/// What the details overlay shows for a target, as text to wrap at
/// `width`.
pub fn details(
    model: &Model,
    data: &Data,
    target: Target,
    width: u16,
) -> (String, Vec<Line<'static>>) {
    let width = usize::from(width);
    let mut out = Lines::new(width);
    let shell = data.shell();
    let thread = data.mirror(model).and_then(|m| m.stream.thread());
    match target {
        Target::Thread(id) => {
            let Some(summary) = shell.and_then(|s| s.thread(id)) else {
                return ("Task".to_owned(), vec![Line::styled("gone", dim())]);
            };
            let card = card(model, data, CardId::Session(id));
            let state = State::of_thread(summary);
            out.pair("state", state.label(), state.mark(0).1);
            if let Some(card) = &card {
                out.pair("doing", &card.doing, Style::new());
            }
            if let Some(project) = shell.and_then(|s| s.project(summary.project)) {
                out.pair("folder", &project.root, Style::new());
            }
            out.pair(
                "agent",
                &format!("{} · {}", summary.provider.0, summary.model.model.0),
                Style::new(),
            );
            out.pair("access", permission(summary.permission_mode), Style::new());
            out.pair("turns", &summary.turns.to_string(), Style::new());
            if let Some(thread) = thread {
                if let Some(plan) = latest_plan(thread) {
                    out.heading("Plan");
                    out.text(plan, Style::new());
                }
                out.heading("Changed files");
                let files = changed_files(thread);
                if files.is_empty() {
                    out.text("none yet", dim());
                }
                for (path, kind) in files {
                    let (mark, style) = match kind {
                        FileChangeKind::Add => ("A", theme::ok()),
                        FileChangeKind::Modify => ("M", theme::working()),
                        FileChangeKind::Delete => ("D", theme::error()),
                    };
                    out.lines.push(Line::from(vec![
                        Span::styled(format!("{mark} "), style),
                        Span::raw(path),
                    ]));
                }
            }
            if let Some(card) = card {
                out.heading("Threads");
                for (path, node) in card.root.walk() {
                    let (mark, style) = node.state.mark(model.spin);
                    out.lines.push(Line::from(vec![
                        Span::styled(branch(&path), dim()),
                        Span::styled(format!("{mark} "), style),
                        Span::raw(node.title.clone()),
                    ]));
                }
            }
            (summary.title.clone(), out.lines)
        }
        Target::Agent { item, .. } => {
            let Some(item) = thread.and_then(|t| t.item(item)) else {
                return ("Subagent".to_owned(), vec![Line::styled("gone", dim())]);
            };
            let input = agent_input(item).cloned().unwrap_or_default();
            let state = State::of_item(item.status());
            out.pair("state", state.label(), state.mark(0).1);
            if let Some(kind) = input.get("subagent_type").and_then(|v| v.as_str()) {
                out.pair("type", kind, Style::new());
            }
            if let Some(prompt) = input.get("prompt").and_then(|v| v.as_str()) {
                out.heading("Asked");
                out.text(prompt, Style::new());
            }
            if let Some(ItemResult::Tool { output, is_error }) = item.result() {
                out.heading(if *is_error { "Failed" } else { "Reported" });
                out.text(&transcript::output_text(output), Style::new());
            }
            (agent_title(&input), out.lines)
        }
    }
}

const fn permission(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::ApprovalRequired => "approval required",
        PermissionMode::AutoAcceptEdits => "accepts edits",
        PermissionMode::Auto => "auto",
        PermissionMode::FullAccess => "full access",
    }
}

fn latest_plan(thread: &Thread) -> Option<&str> {
    thread.items().iter().rev().find_map(|i| match i.content() {
        ItemContent::Provider(ProviderContent::Plan { text }) => Some(text.as_str()),
        _ => None,
    })
}

/// Every file the thread changed, once each, by its latest change.
fn changed_files(thread: &Thread) -> Vec<(String, FileChangeKind)> {
    let mut files: Vec<(String, FileChangeKind)> = Vec::new();
    for item in thread.items() {
        if let ItemContent::Provider(ProviderContent::FileChange { files: changed }) =
            item.content()
        {
            for f in changed {
                files.retain(|(p, _)| p != &f.path);
                files.push((f.path.clone(), f.change));
            }
        }
    }
    files
}

/// Detail lines, wrapped to a width.
struct Lines {
    width: usize,
    lines: Vec<Line<'static>>,
}

impl Lines {
    const fn new(width: usize) -> Self {
        Self {
            width,
            lines: Vec::new(),
        }
    }

    fn pair(&mut self, key: &str, value: &str, style: Style) {
        const KEY: usize = 8;
        let rows = transcript::wrap(value, self.width.saturating_sub(KEY).max(1));
        for (n, row) in rows.into_iter().enumerate() {
            let key = if n == 0 { key } else { "" };
            self.lines.push(Line::from(vec![
                Span::styled(format!("{key:<KEY$}"), dim()),
                Span::styled(row, style),
            ]));
        }
    }

    fn heading(&mut self, text: &str) {
        self.lines.push(Line::default());
        self.lines.push(Line::styled(text.to_owned(), bold()));
    }

    fn text(&mut self, text: &str, style: Style) {
        for row in transcript::wrap(text, self.width.max(1)) {
            self.lines.push(Line::styled(row, style));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::branch;

    #[test]
    fn branches_draw_the_tree() {
        assert_eq!(branch(&[]), "");
        assert_eq!(branch(&[false]), "├ ");
        assert_eq!(branch(&[true]), "└ ");
        assert_eq!(branch(&[false, true]), "│ └ ");
        assert_eq!(branch(&[true, false]), "  ├ ");
    }
}
