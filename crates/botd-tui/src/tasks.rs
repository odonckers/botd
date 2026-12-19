//! What the task pane shows: a card for each task, with the tree of
//! threads working on it.
//!
//! A bot's thread shows the bot's tasks, each with its worker threads as a
//! tree by the thread that started them, and its subtasks under it. A plain
//! session has no tasks, so it stands as its own one task, with the threads
//! it started and the subagents its agent ran under it. Only this module
//! reads the mirrors for that; the pane, the task menu and the details draw
//! what it returns.

use botd_client::domain::{BotId, OrderKind, TaskId, TaskPhase};
use botd_client::domain::{
    FileChangeKind, HarnessContent, Item, ItemContent, ItemId, ItemResult, ItemStatus,
    PermissionMode, Thread, ThreadId,
};
use botd_client::protocol::{ShellSnapshot, TaskSummary, ThreadStatus, ThreadSummary};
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

    const fn of_task(task: &TaskSummary) -> Self {
        match task.phase {
            _ if task.needs_user => Self::Waiting,
            TaskPhase::Queued => Self::Idle,
            TaskPhase::Working => Self::Working,
            TaskPhase::Done => Self::Done,
            TaskPhase::Failed | TaskPhase::Cancelled => Self::Failed,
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

/// Which task a card shows: one of a bot's tasks, or a plain session
/// standing as its own task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CardId {
    Task(TaskId),
    Session(ThreadId),
}

impl CardId {
    /// What the details overlay shows for the card.
    pub const fn target(self) -> Target {
        match self {
            Self::Task(task) => Target::Task(task),
            Self::Session(thread) => Target::Thread(thread),
        }
    }
}

/// What a row of the thread tree opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A thread botd runs, opened in the main pane.
    Thread(ThreadId),
    /// A task, opened in its own menu.
    Task(TaskId),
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
    /// The thread its chat is in: its first worker, or else its bot's
    /// standing thread.
    pub chat: Option<ThreadId>,
    /// Its threads and subtasks, as trees.
    pub roots: Vec<Node>,
}

impl Card {
    /// Every node of every tree, depth first, each with its path.
    pub fn nodes(&self) -> Vec<(Vec<bool>, &Node)> {
        self.roots.iter().flat_map(Node::walk).collect()
    }
}

/// The tasks of what is on screen: a bot's tasks on its threads, or the
/// session itself.
pub fn cards(model: &Model, data: &Data) -> Vec<Card> {
    let Some(id) = model.thread() else {
        return Vec::new();
    };
    let Some(shell) = data.shell() else {
        return Vec::new();
    };
    let Some(summary) = shell.thread(id) else {
        return Vec::new();
    };
    if let Some(bot) = summary.bot {
        return bot_cards(shell, bot);
    }
    let thread = data.mirror(model).and_then(|m| m.stream.thread());
    let state = State::of_thread(summary);
    let mut children = started(shell, id);
    children.extend(thread.map_or_else(Vec::new, |t| agents(id, t)));
    vec![Card {
        id: CardId::Session(id),
        title: summary.title.clone(),
        state,
        doing: doing(state, thread),
        chat: Some(id),
        roots: vec![Node {
            target: Target::Thread(id),
            title: "conversation".to_owned(),
            state,
            children,
        }],
    }]
}

/// How many finished tasks a bot's pane keeps under its open ones.
const FINISHED: usize = 5;

/// A bot's top-level tasks: open ones by latest change, then the latest
/// finished ones.
fn bot_cards(shell: &ShellSnapshot, bot: BotId) -> Vec<Card> {
    let standing = shell.bot(bot).and_then(|b| b.standing_thread);
    let mut tasks: Vec<&TaskSummary> = shell
        .tasks
        .iter()
        .filter(|t| t.bot == bot && t.parent.is_none())
        .collect();
    tasks.sort_by_key(|t| (!open(t.phase), std::cmp::Reverse(t.updated_at)));
    let open_count = tasks.iter().filter(|t| open(t.phase)).count();
    tasks.truncate(open_count + FINISHED);
    tasks
        .into_iter()
        .map(|task| task_card(shell, task, standing))
        .collect()
}

fn task_card(shell: &ShellSnapshot, task: &TaskSummary, standing: Option<ThreadId>) -> Card {
    Card {
        id: CardId::Task(task.id),
        title: task.title.clone(),
        state: State::of_task(task),
        doing: waits(shell, task)
            .or_else(|| task.doing.clone())
            .unwrap_or_else(|| State::of_task(task).label().to_owned()),
        chat: task.threads.first().copied().or(standing),
        roots: task_tree(shell, task),
    }
}

/// What holds a task back, in a line: the first task it waits on, and
/// how many more. A task waits to start before it waits to finish.
fn waits(shell: &ShellSnapshot, task: &TaskSummary) -> Option<String> {
    let first = task
        .waiting_on
        .iter()
        .find(|l| l.kind == OrderKind::StartAfter)
        .or_else(|| task.waiting_on.first())?;
    let what = match first.kind {
        OrderKind::StartAfter => "waits to start on",
        OrderKind::FinishAfter => "waits to finish on",
    };
    let title = shell
        .task(first.task)
        .map_or_else(|| first.task.to_string(), |t| t.title.clone());
    let more = match task.waiting_on.len() - 1 {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Some(format!("{what} {title}{more}"))
}

const fn open(phase: TaskPhase) -> bool {
    matches!(phase, TaskPhase::Queued | TaskPhase::Working)
}

/// A task's threads, each under the thread that started it, then its
/// subtasks with theirs.
fn task_tree(shell: &ShellSnapshot, task: &TaskSummary) -> Vec<Node> {
    let ours = |t: &ThreadSummary| t.task == Some(task.id);
    let mut roots: Vec<Node> = shell
        .threads
        .iter()
        .filter(|t| {
            ours(t)
                && t.parent
                    .and_then(|p| shell.thread(p))
                    .is_none_or(|p| !ours(p))
        })
        .map(|t| thread_node(shell, t))
        .collect();
    roots.extend(
        shell
            .tasks
            .iter()
            .filter(|sub| sub.parent == Some(task.id))
            .map(|sub| Node {
                target: Target::Task(sub.id),
                title: format!("subtask: {}", sub.title),
                state: State::of_task(sub),
                children: task_tree(shell, sub),
            }),
    );
    roots
}

fn thread_node(shell: &ShellSnapshot, thread: &ThreadSummary) -> Node {
    Node {
        target: Target::Thread(thread.id),
        title: thread.title.clone(),
        state: State::of_thread(thread),
        children: started(shell, thread.id),
    }
}

/// The threads `parent` started, with the ones they started.
fn started(shell: &ShellSnapshot, parent: ThreadId) -> Vec<Node> {
    shell
        .threads
        .iter()
        .filter(|t| t.parent == Some(parent))
        .map(|t| thread_node(shell, t))
        .collect()
}

/// Whether anything on screen in the pane is working, so its spinner
/// needs frames.
pub fn working(cards: &[Card]) -> bool {
    cards.iter().any(|c| {
        c.state == State::Working || c.nodes().iter().any(|(_, n)| n.state == State::Working)
    })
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

/// What a call that reaches another thread or task did, as the chat shows
/// it in its tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// A subagent the agent ran inside its own turn.
    Agent,
    /// A worker thread a bot started with `start_worker`.
    Started,
    /// A subtask filed with `create_subtask`.
    Subtask,
    /// A message sent to a thread with `message_thread`.
    Messaged,
}

impl Reach {
    /// The verb before the title, empty for a subagent.
    pub const fn verb(self) -> &'static str {
        match self {
            Self::Agent => "",
            Self::Started => "started ",
            Self::Subtask => "filed ",
            Self::Messaged => "messaged ",
        }
    }
}

/// How an item reaches another thread or task, with the line it shows,
/// or `None` for any other item.
pub fn reach(item: &Item) -> Option<(Reach, String)> {
    let ItemContent::Harness(HarnessContent::Tool { name, input }) = item.content() else {
        return None;
    };
    let text = |key: &str| {
        input
            .get(key)
            .and_then(|v| v.as_str())
            .map(|t| first_line(t).to_owned())
    };
    match name.as_str() {
        n if AGENT_TOOLS.contains(&n) => Some((Reach::Agent, agent_title(input))),
        "mcp__botd__start_worker" => Some((
            Reach::Started,
            text("title")
                .or_else(|| text("prompt"))
                .unwrap_or_else(|| "a worker".to_owned()),
        )),
        "mcp__botd__create_subtask" => Some((
            Reach::Subtask,
            text("title").unwrap_or_else(|| "a subtask".to_owned()),
        )),
        "mcp__botd__message_thread" => Some((
            Reach::Messaged,
            text("text").unwrap_or_else(|| "a thread".to_owned()),
        )),
        _ => None,
    }
}

pub fn agent_input(item: &Item) -> Option<&serde_json::Value> {
    match item.content() {
        ItemContent::Harness(HarnessContent::Tool { name, input })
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
        ItemContent::Harness(content) => match content {
            HarnessContent::AssistantMessage { .. } => "writing".to_owned(),
            HarnessContent::Reasoning { .. } => "thinking".to_owned(),
            HarnessContent::Plan { .. } => "planning".to_owned(),
            HarnessContent::Command { command } => format!("$ {}", first_line(command)),
            HarnessContent::FileChange { files } => files
                .first()
                .map_or_else(|| "editing".to_owned(), |f| format!("editing {}", f.path)),
            HarnessContent::Tool { name, input } => match agent_input(item) {
                Some(input) => format!("agent: {}", agent_title(input)),
                None => format!("{name} {}", transcript::input_summary(input)),
            },
        },
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

/// The card with `id`, if it is still on screen, or a subtask of a task
/// that is.
pub fn card(model: &Model, data: &Data, id: CardId) -> Option<Card> {
    if let CardId::Task(task) = id {
        let shell = data.shell()?;
        let task = shell.task(task)?;
        let standing = shell.bot(task.bot).and_then(|b| b.standing_thread);
        return Some(task_card(shell, task, standing));
    }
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
        Target::Task(id) => task_details(model, data, id, out),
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
                &format!("{} · {}", summary.profile.0, summary.model.model.0),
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
                for (path, node) in card.nodes() {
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

/// A task's details: where it stands, its bot and folder, and its tree.
fn task_details(
    model: &Model,
    data: &Data,
    id: TaskId,
    mut out: Lines,
) -> (String, Vec<Line<'static>>) {
    let shell = data.shell();
    let Some(card) = card(model, data, CardId::Task(id)) else {
        return ("Task".to_owned(), vec![Line::styled("gone", dim())]);
    };
    let task = shell.and_then(|s| s.task(id));
    out.pair("state", card.state.label(), card.state.mark(0).1);
    out.pair("doing", &card.doing, Style::new());
    if let Some(task) = task {
        if let Some(bot) = shell.and_then(|s| s.bot(task.bot)) {
            out.pair("bot", &bot.name, Style::new());
        }
        if let Some(project) = task.project.and_then(|p| shell?.project(p)) {
            out.pair("folder", &project.root, Style::new());
        }
        if task.open_decisions > 0 {
            out.pair(
                "waiting",
                &format!("{} decisions", task.open_decisions),
                theme::attention(),
            );
        }
        if !task.after.is_empty() {
            out.heading("After");
            for link in &task.after {
                let other = shell.and_then(|s| s.task(link.task));
                let title = other.map_or_else(|| link.task.to_string(), |t| t.title.clone());
                let (mark, style) = other.map_or(("?", dim()), |t| State::of_task(t).mark(0));
                let held = task.waiting_on.iter().any(|w| w.task == link.task);
                let kind = match link.kind {
                    OrderKind::StartAfter => "start after",
                    OrderKind::FinishAfter => "finish after",
                };
                out.lines.push(Line::from(vec![
                    Span::styled(format!("{mark} "), style),
                    Span::styled(
                        format!("{kind}  "),
                        if held { theme::attention() } else { dim() },
                    ),
                    Span::raw(title),
                ]));
            }
        }
    }
    out.heading("Threads");
    if card.roots.is_empty() {
        out.text("none yet", dim());
    }
    for (path, node) in card.nodes() {
        let (mark, style) = node.state.mark(model.spin);
        out.lines.push(Line::from(vec![
            Span::styled(branch(&path), dim()),
            Span::styled(format!("{mark} "), style),
            Span::raw(node.title.clone()),
        ]));
    }
    (card.title, out.lines)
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
        ItemContent::Harness(HarnessContent::Plan { text }) => Some(text.as_str()),
        _ => None,
    })
}

/// Every file the thread changed, once each, by its latest change.
pub fn changed_files(thread: &Thread) -> Vec<(String, FileChangeKind)> {
    let mut files: Vec<(String, FileChangeKind)> = Vec::new();
    for item in thread.items() {
        if let ItemContent::Harness(HarnessContent::FileChange { files: changed }) = item.content()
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
