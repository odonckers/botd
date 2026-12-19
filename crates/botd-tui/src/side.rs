//! The task pane, the task menu and the details overlay: decisions
//! waiting at the top, then a card for each task with its thread tree.
//! The update function hit-tests taps against the same rows.

use botd_client::domain::{Attention, DecisionKind, ThreadId, Timestamp};
use botd_client::protocol::{AgentDecision, Decision, ShellSnapshot};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

use crate::model::{Data, Focus, Model};
use crate::tasks::{self, Card, Target};
use crate::theme::{self, Badge, bold, dim};
use crate::view::{clip, edge, focused, pane, text_width};

/// What a tap on a row of the pane does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Opens the session of the decision with this index.
    Decision(usize),
    /// Selects the task with this index and opens its menu.
    Card(usize),
    /// Opens a thread of a task.
    Open(Target),
}

/// One line of the pane and what a tap on it does.
pub struct Row {
    pub line: Line<'static>,
    pub hit: Option<Hit>,
}

/// What a row of the task menu opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuPick {
    Details,
    Chat,
    Open(Target),
}

/// One item of the decision queue: a harness's request, or a decision
/// an agent or botd raised.
#[derive(Clone, Copy, Debug)]
pub enum Queued<'a> {
    Request(&'a Decision),
    Agent(&'a AgentDecision),
}

impl Queued<'_> {
    pub const fn thread(self) -> ThreadId {
        match self {
            Self::Request(d) => d.thread,
            Self::Agent(d) => d.thread,
        }
    }

    const fn raised_at(self) -> Timestamp {
        match self {
            Self::Request(d) => d.raised_at,
            Self::Agent(d) => d.raised_at,
        }
    }

    /// The row's mark and words: `!` for what needs an action, `?` for
    /// a question to answer.
    pub fn label(self, shell: &ShellSnapshot) -> String {
        let thread = || {
            shell
                .thread(self.thread())
                .map_or("?", |t| t.title.as_str())
                .to_owned()
        };
        match self {
            Self::Request(_) => format!("! {}", thread()),
            Self::Agent(d) => match d.kind {
                DecisionKind::Question => format!("? {}", d.question),
                // The composer answers questions only: an approval of a
                // held step is answered with `bot decide`.
                DecisionKind::Approval { .. } => format!("! {}", d.question),
                DecisionKind::Attention { cause } => format!("! {}", attention(cause)),
            },
        }
    }
}

/// What an attention item asks of the person, in a few words.
const fn attention(cause: Attention) -> &'static str {
    match cause {
        Attention::MemoryUnreachable => "memory unreachable",
        Attention::CaptureUnfiled { .. } => "a capture was not filed",
        Attention::HopLimit { .. } => "a chain of bots passed max_hops",
    }
}

/// The decision queue, oldest first: harness requests and agent
/// decisions in one list.
pub fn queue(shell: Option<&ShellSnapshot>) -> Vec<Queued<'_>> {
    let Some(shell) = shell else {
        return Vec::new();
    };
    let mut queue: Vec<Queued> = shell
        .decisions
        .iter()
        .map(Queued::Request)
        .chain(shell.agent_decisions.iter().map(Queued::Agent))
        .collect();
    queue.sort_by_key(|q| q.raised_at());
    queue
}

/// How many rows of the pane can be selected: decisions, then tasks.
pub fn choices(model: &Model, data: &Data) -> usize {
    queue(data.shell()).len() + tasks::cards(model, data).len()
}

/// The task selected in the pane, if the selection is on a task.
pub fn selected_card(model: &Model, data: &Data) -> Option<Card> {
    let n = model.side_selected.checked_sub(queue(data.shell()).len())?;
    tasks::cards(model, data).into_iter().nth(n)
}

/// The pane's rows at `width`, and the range of rows the selection
/// covers, which the pane keeps in view.
pub fn rows(model: &Model, data: &Data, width: u16) -> (Vec<Row>, (usize, usize)) {
    let focus = focused(model) == Some(Focus::Side);
    let empty = ShellSnapshot::default();
    let shell = data.shell().unwrap_or(&empty);
    let mut rows = vec![Row {
        line: Line::styled("Decisions", bold()),
        hit: None,
    }];
    let mut span = (0, 0);
    let queue = queue(Some(shell));
    if queue.is_empty() {
        rows.push(plain(Line::styled("  none waiting", dim())));
    }
    for (n, decision) in queue.iter().enumerate() {
        let chosen = n == model.side_selected;
        let style = if focus && chosen {
            theme::chosen()
        } else {
            theme::attention()
        };
        if chosen {
            span = (rows.len(), rows.len());
        }
        rows.push(Row {
            line: Line::styled(clip(&decision.label(shell), width), style),
            hit: Some(Hit::Decision(n)),
        });
    }
    let cards = tasks::cards(model, data);
    if cards.is_empty() {
        rows.push(plain(Line::default()));
        rows.push(plain(Line::styled("No tasks yet", dim())));
    }
    for (n, card) in cards.iter().enumerate() {
        rows.push(plain(Line::default()));
        let chosen = queue.len() + n == model.side_selected;
        let start = rows.len();
        card_rows(&mut rows, model, card, n, width, (focus, chosen));
        if chosen {
            span = (start, rows.len() - 1);
        }
    }
    (rows, span)
}

fn plain(line: Line<'static>) -> Row {
    Row { line, hit: None }
}

/// A task as a card: its state and title on the top edge, what it is doing,
/// then its thread tree unless folded.
fn card_rows(
    rows: &mut Vec<Row>,
    model: &Model,
    card: &Card,
    n: usize,
    width: u16,
    (focus, chosen): (bool, bool),
) {
    let set = model.look.border_set();
    let edge_style = match (focus, chosen) {
        (true, true) => theme::focused_border(),
        (false, true) => Style::new(),
        _ => theme::quiet_border(),
    };
    let title_style = if focus && chosen {
        theme::accent().add_modifier(Modifier::BOLD)
    } else {
        bold()
    };
    let inner = width.saturating_sub(4);
    let (mark, mark_style) = card.state.mark(model.spin);
    let title = clip(&card.title, inner.saturating_sub(3));
    let used = 4 + text_width(&title) + 2;
    let fill = set
        .horizontal_top
        .repeat(usize::from(width.saturating_sub(used)));
    rows.push(Row {
        line: Line::from(vec![
            Span::styled(format!("{} ", set.top_left), edge_style),
            Span::styled(format!("{mark} "), mark_style),
            Span::styled(title, title_style),
            Span::styled(format!(" {fill}{}", set.top_right), edge_style),
        ]),
        hit: Some(Hit::Card(n)),
    });
    let side = |spans: Vec<Span<'static>>| {
        let used: u16 = spans.iter().map(|s| text_width(&s.content)).sum();
        let mut line = vec![Span::styled(format!("{} ", set.vertical_left), edge_style)];
        line.extend(spans);
        line.push(Span::raw(
            " ".repeat(usize::from(inner.saturating_sub(used))),
        ));
        line.push(Span::styled(format!(" {}", set.vertical_right), edge_style));
        Line::from(line)
    };
    rows.push(Row {
        line: side(vec![Span::styled(clip(&card.doing, inner), dim())]),
        hit: Some(Hit::Card(n)),
    });
    let nodes = card.nodes();
    if model.folded.contains(&card.id) {
        let text = format!("▸ {} threads", nodes.len());
        rows.push(Row {
            line: side(vec![Span::styled(clip(&text, inner), dim())]),
            hit: Some(Hit::Card(n)),
        });
    } else {
        for (path, node) in nodes {
            let (mark, style) = node.state.mark(model.spin);
            let branch = tasks::branch(&path);
            let room = inner.saturating_sub(text_width(&branch) + 2);
            rows.push(Row {
                line: side(vec![
                    Span::styled(branch, dim()),
                    Span::styled(format!("{mark} "), style),
                    Span::raw(clip(&node.title, room)),
                ]),
                hit: Some(Hit::Open(node.target)),
            });
        }
    }
    rows.push(plain(Line::styled(
        format!(
            "{}{}{}",
            set.bottom_left,
            set.horizontal_bottom
                .repeat(usize::from(width.saturating_sub(2))),
            set.bottom_right
        ),
        edge_style,
    )));
}

/// The first row the pane shows, so the selection stays in view.
pub fn first_row(span: (usize, usize), height: u16) -> usize {
    let height = usize::from(height).max(1);
    (span.1 + 1).saturating_sub(height).min(span.0)
}

pub fn block(model: &Model, data: &Data) -> Block<'static> {
    let has_focus = focused(model) == Some(Focus::Side);
    let mut title = vec![];
    if has_focus && model.panes {
        title.push(Span::styled(Badge::Pane.label(), Badge::Pane.style()));
    }
    let title_style = if has_focus {
        theme::accent().add_modifier(Modifier::BOLD)
    } else {
        bold()
    };
    title.push(Span::styled(" Tasks ", title_style));
    let mut block = crate::view::panel(model.look, crate::view::is_wide(model))
        .border_style(edge(model, has_focus))
        .title_top(Line::from(title));
    let total = choices(model, data);
    if has_focus && total > 0 {
        let at = model.side_selected.min(total - 1) + 1;
        block = block.title_bottom(
            Line::styled(format!(" {at} of {total} "), theme::accent()).right_aligned(),
        );
    }
    block
}

/// Where the pane's rows are drawn inside `area`.
pub fn inner(model: &Model, data: &Data, area: Rect) -> Rect {
    block(model, data).inner(area)
}

pub fn draw(frame: &mut Frame, model: &Model, data: &Data, area: Rect) {
    frame.render_widget(Clear, area);
    frame.render_widget(block(model, data), area);
    let inner = inner(model, data, area);
    let (rows, span) = rows(model, data, inner.width);
    let first = first_row(span, inner.height);
    let lines: Vec<Line> = rows.into_iter().skip(first).map(|r| r.line).collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// The task menu's rows: details, chat, then each thread of the tree.
pub fn menu(model: &Model, card: &Card, width: u16) -> Vec<(Line<'static>, MenuPick)> {
    let mut rows = vec![
        (
            Line::from(vec![
                Span::styled("d ", theme::accent()),
                Span::raw("Details"),
            ]),
            MenuPick::Details,
        ),
        (
            Line::from(vec![Span::styled("c ", theme::accent()), Span::raw("Chat")]),
            MenuPick::Chat,
        ),
    ];
    for (path, node) in card.nodes() {
        let (mark, style) = node.state.mark(model.spin);
        let branch = tasks::branch(&path);
        let room = width.saturating_sub(text_width(&branch) + 6);
        rows.push((
            Line::from(vec![
                Span::raw("  "),
                Span::styled(branch, dim()),
                Span::styled(format!("{mark} "), style),
                Span::raw(clip(&node.title, room)),
            ]),
            MenuPick::Open(node.target),
        ));
    }
    rows
}

pub fn draw_menu(
    frame: &mut Frame,
    model: &Model,
    data: &Data,
    (card, selected): (tasks::CardId, usize),
    (area, inner): (Rect, Rect),
) {
    frame.render_widget(Clear, area);
    let Some(card) = tasks::card(model, data, card) else {
        return;
    };
    let (mark, mark_style) = card.state.mark(model.spin);
    frame.render_widget(
        pane(model.look)
            .border_style(theme::focused_border())
            .title(Line::from(vec![
                Span::raw(" "),
                Span::styled(format!("{mark} "), mark_style),
                Span::styled(
                    format!("{} ", clip(&card.title, area.width.saturating_sub(8))),
                    theme::accent().add_modifier(Modifier::BOLD),
                ),
            ])),
        area,
    );
    let lines: Vec<Line> = menu(model, &card, inner.width)
        .into_iter()
        .enumerate()
        .map(|(n, (line, _))| {
            let mut spans = vec![if n == selected {
                Span::styled("› ", theme::chosen())
            } else {
                Span::raw("  ")
            }];
            spans.extend(line.spans.into_iter().map(|span| {
                if n == selected && span.style == Style::new() {
                    span.style(theme::chosen())
                } else {
                    span
                }
            }));
            Line::from(spans)
        })
        .collect();
    let first = first_row((selected, selected), inner.height);
    frame.render_widget(Paragraph::new(lines[first..].to_vec()), inner);
}

pub fn draw_details(
    frame: &mut Frame,
    model: &Model,
    data: &Data,
    (target, scroll): (Target, u16),
    (area, inner): (Rect, Rect),
) {
    frame.render_widget(Clear, area);
    let (title, lines) = tasks::details(model, data, target, inner.width);
    frame.render_widget(
        pane(model.look)
            .border_style(theme::focused_border())
            .title(Span::styled(
                format!(" {} ", clip(&title, area.width.saturating_sub(4))),
                theme::accent().add_modifier(Modifier::BOLD),
            )),
        area,
    );
    let skip = usize::from(scroll).min(lines.len().saturating_sub(1));
    frame.render_widget(Paragraph::new(lines[skip..].to_vec()), inner);
}
