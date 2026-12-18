//! The conversation as lines for a given width: each turn's prompt, its
//! items in order, text still streaming, its requests and how it ended.

use std::collections::HashMap;

use botd_client::ThreadMirror;
use botd_client::domain::{
    DeltaChannel, FileChangeKind, Item, ItemContent, ItemResult, ItemStatus, ProviderContent,
    Request, RequestAnswer, RequestDetails, RequestResolution, Thread, TurnId, TurnOutcome,
    TurnPhase,
};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use crate::theme::{self, bold, dim};

/// Lines of command or tool output shown under the item.
const OUTPUT_LINES: usize = 4;
/// Lines of reasoning shown before it is cut.
const REASONING_LINES: usize = 3;

/// The first open request of the thread: the one answer keys go to.
pub fn open_request(thread: &Thread) -> Option<&Request> {
    thread.requests().iter().find(|r| r.is_open())
}

/// The labels of the answers a request offers to the number keys.
pub fn choices(details: &RequestDetails) -> Vec<&str> {
    match details {
        RequestDetails::Approval { options, .. } => {
            options.iter().map(|o| o.label.as_str()).collect()
        }
        RequestDetails::Question { questions } => match questions.as_slice() {
            [only] => only.options.iter().map(|o| o.label.as_str()).collect(),
            _ => Vec::new(),
        },
    }
}

/// The answer that picking choice `n` gives, when there is one.
pub fn choose(details: &RequestDetails, n: usize) -> Option<RequestAnswer> {
    match details {
        RequestDetails::Approval { options, .. } => options.get(n).map(|o| RequestAnswer::Choose {
            option: o.id.clone(),
        }),
        RequestDetails::Question { questions } => {
            let [only] = questions.as_slice() else {
                return None;
            };
            let option = only.options.get(n)?;
            Some(RequestAnswer::Answers {
                answers: [(
                    only.id.clone(),
                    botd_client::domain::QuestionAnswer {
                        selected: vec![option.id.clone()],
                        text: None,
                    },
                )]
                .into(),
            })
        }
    }
}

/// The answer the composer's text gives, for a question that takes text.
pub fn answer_text(details: &RequestDetails, text: &str) -> Option<RequestAnswer> {
    let RequestDetails::Question { questions } = details else {
        return None;
    };
    let [only] = questions.as_slice() else {
        return None;
    };
    (only.free_text || only.options.is_empty()).then(|| RequestAnswer::Answers {
        answers: [(
            only.id.clone(),
            botd_client::domain::QuestionAnswer {
                selected: Vec::new(),
                text: Some(text.to_owned()),
            },
        )]
        .into(),
    })
}

/// Breaks `text` into lines at most `width` columns wide, at spaces where
/// it can.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut used = 0;
        let mut space: Option<usize> = None;
        for c in paragraph.chars() {
            let c = if c == '\t' { ' ' } else { c };
            let w = c.width().unwrap_or(0);
            if used + w > width && !line.is_empty() {
                if c == ' ' {
                    // The space that overflows is the break itself.
                    out.push(std::mem::take(&mut line));
                    used = 0;
                    space = None;
                    continue;
                }
                match space {
                    Some(at) if at > 0 => {
                        let rest = line[at + 1..].to_owned();
                        line.truncate(at);
                        out.push(std::mem::replace(&mut line, rest));
                    }
                    _ => out.push(std::mem::take(&mut line)),
                }
                used = line.chars().filter_map(UnicodeWidthChar::width).sum();
                space = None;
            }
            if c == ' ' {
                space = Some(line.len());
            }
            line.push(c);
            used += w;
        }
        out.push(line);
    }
    out
}

/// Lines out, each with a prefix on its first line and an indent after.
struct Out {
    width: usize,
    lines: Vec<Line<'static>>,
}

impl Out {
    fn text(&mut self, first: &str, text: &str, style: Style) {
        self.text_styled(first, Style::new(), text, style);
    }

    fn text_styled(&mut self, first: &str, prefix_style: Style, text: &str, style: Style) {
        let indent = first
            .chars()
            .filter_map(UnicodeWidthChar::width)
            .sum::<usize>();
        let rest = " ".repeat(indent);
        for (n, line) in wrap(text, self.width.saturating_sub(indent))
            .into_iter()
            .enumerate()
        {
            let prefix = if n == 0 { first } else { rest.as_str() };
            self.lines.push(Line::from(vec![
                Span::styled(prefix.to_owned(), prefix_style),
                Span::styled(line, style),
            ]));
        }
    }

    /// A tool-like item: its status mark in color, then `name` in the tool
    /// style and `text` wrapped under it.
    fn marked(&mut self, status: ItemStatus, name: &str, text: &str, style: Style) {
        let (mark, mark_style) = mark(status);
        let first = format!("{mark} {name}");
        let indent = first
            .chars()
            .filter_map(UnicodeWidthChar::width)
            .sum::<usize>();
        let rest = " ".repeat(indent);
        for (n, line) in wrap(text, self.width.saturating_sub(indent))
            .into_iter()
            .enumerate()
        {
            let prefix = if n == 0 {
                vec![
                    Span::styled(format!("{mark} "), mark_style),
                    Span::styled(name.to_owned(), theme::tool()),
                ]
            } else {
                vec![Span::raw(rest.clone())]
            };
            let mut spans = prefix;
            spans.push(Span::styled(line, style));
            self.lines.push(Line::from(spans));
        }
    }

    /// At most `max` lines of `text`, the last ones if `tail`, with a note
    /// of how many were left out.
    fn clipped(&mut self, first: &str, text: &str, max: usize, tail: bool) {
        let all: Vec<&str> = text.trim_end().lines().collect();
        let (shown, cut) = if all.len() > max {
            if tail {
                (&all[all.len() - max..], all.len() - max)
            } else {
                (&all[..max], all.len() - max)
            }
        } else {
            (&all[..], 0)
        };
        if tail && cut > 0 {
            self.text("  ", &format!("… {cut} more lines"), dim());
        }
        for (n, line) in shown.iter().enumerate() {
            let prefix = if n == 0 { first } else { "    " };
            self.text(prefix, line, dim());
        }
        if !tail && cut > 0 {
            self.text("    ", &format!("… {cut} more lines"), dim());
        }
    }

    fn blank(&mut self) {
        if self.lines.last().is_some_and(|l| l.width() > 0) {
            self.lines.push(Line::default());
        }
    }
}

/// The conversation of `mirror`, wrapped to `width`.
pub fn lines(mirror: &ThreadMirror, width: u16) -> Vec<Line<'static>> {
    let mut out = Out {
        width: usize::from(width).max(8),
        lines: Vec::new(),
    };
    let Some(thread) = mirror.stream.thread() else {
        out.text("", "Waiting for the session…", dim());
        return out.lines;
    };
    let mut items: HashMap<TurnId, Vec<&Item>> = HashMap::new();
    for item in thread.items() {
        items.entry(item.turn()).or_default().push(item);
    }
    let answered_by_keys = open_request(thread).map(Request::id);
    let mut requests: HashMap<TurnId, Vec<&Request>> = HashMap::new();
    for request in thread.requests() {
        requests.entry(request.turn()).or_default().push(request);
    }
    if let Some(first) = thread.turns().first()
        && first.ordinal() > 1
    {
        let earlier = first.ordinal() - 1;
        out.text("", &format!("… {earlier} earlier turns"), dim());
    }
    if thread.turns().is_empty() {
        out.text("", "No messages yet. Write one below.", dim());
    }
    for turn in thread.turns() {
        let turn_items = items.get(&turn.id()).map_or(&[][..], Vec::as_slice);
        let mut at = 0;
        while at < turn_items.len() {
            let run = turn_items[at..]
                .iter()
                .take_while(|i| crate::tasks::reach(i).is_some())
                .count();
            if run > 0 {
                thread_tree(&mut out, &turn_items[at..at + run]);
                at += run;
            } else {
                item_lines(&mut out, mirror, turn_items[at]);
                at += 1;
            }
        }
        for streaming in mirror
            .streaming
            .iter()
            .filter(|s| s.turn == turn.id() && thread.item(s.item).is_none())
        {
            out.blank();
            match streaming.channel {
                DeltaChannel::AssistantText => out.text("", &streaming.text, Style::new()),
                DeltaChannel::Reasoning => {
                    out.clipped("  ", &streaming.text, REASONING_LINES, true);
                }
                DeltaChannel::CommandOutput => {
                    out.clipped("  ⎿ ", &streaming.text, OUTPUT_LINES, true);
                }
            }
        }
        for request in requests.get(&turn.id()).into_iter().flatten() {
            request_lines(&mut out, request, answered_by_keys == Some(request.id()));
        }
        match turn.phase() {
            TurnPhase::Queued => {
                out.blank();
                out.text("", "queued", dim());
            }
            TurnPhase::Starting | TurnPhase::Running | TurnPhase::Finishing => {
                out.blank();
                out.text("", "working…", theme::working());
            }
            TurnPhase::Failed => {
                let why = match turn.outcome() {
                    Some(TurnOutcome::Failed { message }) => message.as_str(),
                    _ => "",
                };
                out.blank();
                out.text_styled(
                    "✗ ",
                    theme::error(),
                    &format!("the turn failed: {why}"),
                    theme::error().add_modifier(Modifier::BOLD),
                );
            }
            TurnPhase::Interrupted => {
                out.blank();
                out.text("", "interrupted", dim());
            }
            TurnPhase::WaitingOnUser | TurnPhase::Completed | TurnPhase::Cancelled => {}
        }
    }
    out.lines
}

fn item_lines(out: &mut Out, mirror: &ThreadMirror, item: &Item) {
    let streamed = |channel| {
        mirror
            .streaming
            .iter()
            .find(|s| s.item == item.id() && s.channel == channel)
            .map(|s| s.text.as_str())
    };
    let status = item.status();
    match item.content() {
        ItemContent::UserMessage(message) => {
            out.blank();
            out.text_styled("› ", theme::user(), &message.text, bold());
        }
        ItemContent::Provider(content) => match content {
            ProviderContent::AssistantMessage { text } => {
                out.blank();
                out.text("", text, Style::new());
            }
            ProviderContent::Reasoning { text } => {
                out.blank();
                out.clipped("  ", text, REASONING_LINES, false);
            }
            ProviderContent::Plan { text } => {
                out.blank();
                out.text_styled("plan ", theme::tool(), text, Style::new());
            }
            ProviderContent::Command { command } => {
                out.blank();
                out.marked(status, "$ ", command, bold());
                match item.result() {
                    Some(ItemResult::Command { output, exit_code }) => {
                        out.clipped("  ⎿ ", output, OUTPUT_LINES, true);
                        if let Some(code) = exit_code.filter(|c| *c != 0) {
                            out.text("    ", &format!("exit {code}"), dim());
                        }
                    }
                    _ => {
                        if let Some(text) = streamed(DeltaChannel::CommandOutput) {
                            out.clipped("  ⎿ ", text, OUTPUT_LINES, true);
                        }
                    }
                }
            }
            ProviderContent::Tool { name, input } => {
                out.blank();
                let summary = input_summary(input);
                out.marked(status, &format!("{name} "), &summary, Style::new());
                if let Some(ItemResult::Tool { output, is_error }) = item.result() {
                    let text = output_text(output);
                    let first = if *is_error { "  ⎿ error: " } else { "  ⎿ " };
                    out.clipped(first, &text, OUTPUT_LINES, false);
                }
            }
            ProviderContent::FileChange { files } => {
                out.blank();
                for file in files {
                    let verb = match file.change {
                        FileChangeKind::Add => "added ",
                        FileChangeKind::Modify => "edited ",
                        FileChangeKind::Delete => "deleted ",
                    };
                    out.marked(status, verb, &file.path, Style::new());
                }
            }
        },
    }
}

/// The threads and tasks the agent reached in a row, as a tree under one
/// heading: subagents and workers it started, subtasks it filed and
/// threads it messaged, each with its state, and a subagent with the first
/// line of what it reported.
fn thread_tree(out: &mut Out, items: &[&Item]) {
    use crate::tasks::Reach;
    let reached: Vec<(&Item, Reach, String)> = items
        .iter()
        .filter_map(|i| crate::tasks::reach(i).map(|(r, t)| (*i, r, t)))
        .collect();
    let Some(last) = reached.len().checked_sub(1) else {
        return;
    };
    out.blank();
    let starts = reached
        .iter()
        .all(|(_, r, _)| matches!(r, Reach::Agent | Reach::Started));
    let heading = match (starts, reached.len()) {
        (true, 1) => "started a thread".to_owned(),
        (true, n) => format!("started {n} threads"),
        (false, 1) => "reached a thread".to_owned(),
        (false, n) => format!("reached {n} threads and tasks"),
    };
    out.text_styled("⑂ ", theme::tool(), &heading, theme::tool());
    for (n, (item, reach, title)) in reached.iter().enumerate() {
        let (branch, under) = if n == last {
            ("└ ", "  ")
        } else {
            ("├ ", "│ ")
        };
        let (mark, mark_style) = mark(item.status());
        let kind = crate::tasks::agent_input(item)
            .and_then(|i| i.get("subagent_type"))
            .and_then(|v| v.as_str())
            .map_or_else(String::new, |k| format!("  {k}"));
        out.lines.push(Line::from(vec![
            Span::styled(format!("  {branch}"), dim()),
            Span::styled(format!("{mark} "), mark_style),
            Span::styled(reach.verb(), dim()),
            Span::raw(title.clone()),
            Span::styled(kind, dim()),
        ]));
        let shown = match item.result() {
            Some(ItemResult::Tool { output, is_error }) if *is_error || *reach == Reach::Agent => {
                Some((output, *is_error))
            }
            _ => None,
        };
        if let Some((output, is_error)) = shown {
            let text = first_line(&output_text(output));
            let first = format!("  {under}  ⎿ {}", if is_error { "error: " } else { "" });
            let room = out.width.saturating_sub(first.chars().count()).max(1);
            let text = wrap(&text, room).into_iter().next().unwrap_or_default();
            out.lines.push(Line::from(vec![
                Span::styled(first, dim()),
                Span::styled(text, dim()),
            ]));
        }
    }
}

/// The mark before a tool-like item, running, done or failed, in its color.
fn mark(status: ItemStatus) -> (&'static str, Style) {
    match status {
        ItemStatus::InProgress => ("…", theme::working()),
        ItemStatus::Completed => ("●", theme::ok()),
        ItemStatus::Failed => ("✗", theme::error()),
        ItemStatus::Interrupted => ("○", dim()),
    }
}

/// A request, with its numbered answers when `keys` says the number keys
/// go to it. Any other open request waits its turn.
fn request_lines(out: &mut Out, request: &Request, keys: bool) {
    out.blank();
    let details = request.details();
    match request.resolution() {
        None => {
            match details {
                RequestDetails::Approval {
                    action, summary, ..
                } => {
                    let what = format!("{action:?}").to_lowercase();
                    out.text_styled(
                        "? ",
                        theme::attention().add_modifier(Modifier::REVERSED),
                        &format!("Allow this {what}?"),
                        bold(),
                    );
                    out.text("  ", summary, Style::new());
                }
                RequestDetails::Question { questions } => {
                    for question in questions {
                        out.text_styled(
                            "? ",
                            bold().add_modifier(Modifier::REVERSED),
                            &question.prompt,
                            bold(),
                        );
                    }
                }
            }
            if !keys {
                out.text("  ", "Waiting for the request above.", dim());
                return;
            }
            for (n, label) in choices(details).iter().enumerate() {
                out.text_styled(
                    &format!("  {} ", n + 1),
                    theme::accent().add_modifier(Modifier::BOLD),
                    label,
                    Style::new(),
                );
            }
            let hint = match details {
                RequestDetails::Question { questions }
                    if questions.len() == 1
                        && (questions[0].free_text || questions[0].options.is_empty()) =>
                {
                    "Pick a number, or write an answer below."
                }
                RequestDetails::Question { questions } if questions.len() > 1 => {
                    "Answer with `bot decide`."
                }
                _ => "Press a number or tap an answer below.",
            };
            out.text("  ", hint, dim());
        }
        Some(resolution) => {
            let text = match resolution {
                RequestResolution::Answered { answer } => {
                    format!("answered: {}", answered_label(details, answer))
                }
                RequestResolution::Withdrawn => "the request was withdrawn".to_owned(),
                RequestResolution::Expired => "the request expired".to_owned(),
            };
            let what = match details {
                RequestDetails::Approval { summary, .. } => summary.clone(),
                RequestDetails::Question { questions } => questions
                    .first()
                    .map(|q| q.prompt.clone())
                    .unwrap_or_default(),
            };
            out.text("? ", &what, dim());
            out.text("  ", &text, dim());
        }
    }
}

fn answered_label(details: &RequestDetails, answer: &RequestAnswer) -> String {
    match (details, answer) {
        (RequestDetails::Approval { options, .. }, RequestAnswer::Choose { option }) => options
            .iter()
            .find(|o| &o.id == option)
            .map_or_else(|| option.clone(), |o| o.label.clone()),
        (RequestDetails::Question { questions }, RequestAnswer::Answers { answers }) => questions
            .iter()
            .filter_map(|q| {
                let a = answers.get(&q.id)?;
                let mut parts: Vec<String> = a
                    .selected
                    .iter()
                    .map(|s| {
                        q.options
                            .iter()
                            .find(|o| &o.id == s)
                            .map_or_else(|| s.clone(), |o| o.label.clone())
                    })
                    .collect();
                parts.extend(a.text.clone());
                Some(parts.join(", "))
            })
            .collect::<Vec<_>>()
            .join("; "),
        _ => String::new(),
    }
}

/// One line that says what a tool call is about.
pub fn input_summary(input: &serde_json::Value) -> String {
    const KEYS: &[&str] = &[
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "description",
    ];
    if let Some(object) = input.as_object() {
        for key in KEYS {
            if let Some(text) = object.get(*key).and_then(|v| v.as_str()) {
                return first_line(text);
            }
        }
    }
    first_line(&input.to_string())
}

pub fn output_text(output: &serde_json::Value) -> String {
    match output {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

fn first_line(text: &str) -> String {
    const MAX: usize = 200;
    let line = text.lines().next().unwrap_or("");
    match line.char_indices().nth(MAX) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::wrap;

    #[test]
    fn wrap_breaks_at_spaces_and_splits_long_words() {
        assert_eq!(wrap("hello there world", 11), ["hello there", "world"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\nb", 10), ["a", "b"]);
        assert_eq!(wrap("", 10), [""]);
    }
}
