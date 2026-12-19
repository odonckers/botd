//! Layout and drawing. Both are functions of the model and the mirrors:
//! the update function hit-tests pointer events against the same layout
//! the frame is drawn from.

use botd_client::domain::ThreadId;
use botd_client::protocol::{ShellSnapshot, ThreadStatus};
use botd_client::{Status, SyncState};
use botd_config::value::{Border, Panes};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph};
use unicode_width::UnicodeWidthChar;

use crate::action::{self, ACTIONS, Action, Context};
use crate::model::{Data, Focus, Host, List, Mode, Model, Overlay, Screen};
use crate::theme::{self, Badge, Look, bold, dim, reversed};
use crate::tools::ToolKind;
use crate::transcript;
use crate::update::contexts;
use crate::vim::selection;

/// From this width the task pane sits beside the conversation.
pub const WIDE: u16 = 80;
const SIDE_WIDTH: u16 = 32;
const COMPOSER_MAX_LINES: u16 = 6;
/// The longest answer label in the options bar, which at narrow widths is
/// a third of the width. The conversation shows it whole.
const BAR_LABEL: u16 = 24;

/// Where everything is for the model's size.
#[derive(Debug, Default)]
pub struct Layout {
    /// The conversation's box, with the session's title on its top edge,
    /// and the lines of text inside it.
    pub transcript_box: Rect,
    pub transcript: Rect,
    /// The composer's box, with the mode on its top edge, and the rows of
    /// text inside it.
    pub composer_box: Rect,
    pub composer: Rect,
    /// The task pane: beside the conversation when wide, over it when
    /// narrow and opened.
    pub side: Option<Rect>,
    pub side_overlay: bool,
    pub bar: Rect,
    pub bar_targets: Vec<(Rect, Action)>,
    /// The floating overlay's box and the rows inside it.
    pub overlay: Option<Rect>,
    pub overlay_rows: Rect,
}

pub fn is_wide(model: &Model) -> bool {
    model.size.0 >= WIDE
}

/// Whether the task pane is on screen.
pub fn side_visible(model: &Model) -> bool {
    is_wide(model) != model.side_toggled
}

/// A pane's box in the configured border style, with a column of room
/// inside its lines.
pub fn pane(look: Look) -> Block<'static> {
    let block = Block::bordered().border_set(look.border_set());
    if look.border == Border::None {
        block
    } else {
        block.padding(Padding::horizontal(1))
    }
}

/// A pane of the screen in the configured style: a box, or under
/// `compact` only the line above it, and the line on its left when it is
/// the task pane beside the conversation.
pub fn panel(look: Look, side: bool) -> Block<'static> {
    if look.panes != Panes::Compact {
        return pane(look);
    }
    let borders = if side {
        Borders::TOP | Borders::LEFT
    } else {
        Borders::TOP
    };
    Block::new()
        .borders(borders)
        .border_set(look.border_set())
        .padding(Padding::horizontal(1))
}

/// The rows a panel's lines take, above and below its text.
fn chrome(look: Look) -> u16 {
    let probe = Rect::new(0, 0, 10, 10);
    probe.height - panel(look, false).inner(probe).height
}

pub fn layout(model: &Model, data: &Data) -> Layout {
    let (width, height) = model.size;
    let entries = bar_entries(model, data);
    let (bar_lines, targets) = place_bar(&entries, width);
    // Every entry stays reachable: the bar takes the lines it needs, up to
    // half the screen.
    let bar_height = n16(bar_lines).clamp(1, (height / 2).max(1)).min(height);
    let bar = Rect::new(0, height - bar_height, width, bar_height);
    let body = Rect::new(0, 0, width, height - bar_height);
    // `relaxed` leaves a space around every pane.
    let gap = u16::from(model.look.panes == Panes::Relaxed && width >= WIDE && body.height > 8);
    let inset = Rect::new(
        gap,
        gap,
        width.saturating_sub(2 * gap),
        body.height.saturating_sub(2 * gap),
    );

    let wide = is_wide(model);
    let side_open = side_visible(model);
    let (main, side) = if wide && side_open {
        let side_width = SIDE_WIDTH.min(width / 2);
        let main_width = inset.width.saturating_sub(side_width + gap);
        (
            Rect::new(inset.x, inset.y, main_width, inset.height),
            Some(Rect::new(
                inset.x + main_width + gap,
                inset.y,
                inset.width - main_width - gap,
                inset.height,
            )),
        )
    } else if side_open {
        (inset, Some(inset))
    } else {
        (inset, None)
    };

    // The composer grows with its text, up to a limit, and leaves the
    // conversation at least its edges.
    let composer_height = model.draft_key().map_or(0, |_| {
        let text = model.draft().map_or("", |d| d.text.as_str());
        let inner = panel(model.look, false).inner(main).width;
        let rows = n16(composer_wrap(text, 0, usize::from(inner.saturating_sub(2)))
            .0
            .len());
        (rows.min(COMPOSER_MAX_LINES) + chrome(model.look)).min(main.height.saturating_sub(2 + gap))
    });
    let between = if composer_height > 0 { gap } else { 0 };
    let transcript_box = Rect::new(
        main.x,
        main.y,
        main.width,
        main.height - composer_height - between,
    );
    let composer_box = Rect::new(
        main.x,
        main.y + transcript_box.height + between,
        main.width,
        composer_height,
    );

    let (overlay, overlay_rows) = match &model.overlay {
        None => (None, Rect::default()),
        Some(Overlay::Picker(_)) => {
            let rows = n16(picker_rows(model, data).len());
            let box_ = centered(body, 64, rows + 3);
            let inner = Rect::new(
                box_.x + 1,
                box_.y + 2,
                box_.width.saturating_sub(2),
                box_.height.saturating_sub(3),
            );
            (Some(box_), inner)
        }
        Some(Overlay::Task { card, .. }) => {
            let rows = crate::tasks::card(model, data, *card)
                .map_or(2, |c| crate::side::menu(model, &c, 0).len());
            let (box_, inner) = inside(centered(body, 48, n16(rows) + 2));
            (
                box_,
                Rect::new(
                    inner.x + 1,
                    inner.y,
                    inner.width.saturating_sub(2),
                    inner.height,
                ),
            )
        }
        Some(Overlay::Help { .. } | Overlay::Details { .. }) => {
            inside(centered(body, 72, body.height))
        }
    };
    Layout {
        transcript: panel(model.look, false).inner(transcript_box),
        transcript_box,
        composer: panel(model.look, false).inner(composer_box),
        composer_box,
        side,
        side_overlay: side.is_some() && !wide,
        bar,
        bar_targets: targets
            .into_iter()
            .filter(|(r, _)| r.y < bar_height)
            .map(|(r, a)| (Rect::new(r.x, r.y + bar.y, r.width, 1), a))
            .collect(),
        overlay,
        overlay_rows,
    }
}

/// A box and the rows inside its lines.
fn inside(box_: Rect) -> (Option<Rect>, Rect) {
    let inner = Rect::new(
        box_.x + 1,
        box_.y + 1,
        box_.width.saturating_sub(2),
        box_.height.saturating_sub(2),
    );
    (Some(box_), inner)
}

/// A box at most `width` by `height`, centered in `area` with a margin.
fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let w = width
        .min(area.width.saturating_sub(2))
        .max(area.width.min(10));
    let h = height
        .min(area.height.saturating_sub(2))
        .max(area.height.min(4));
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}

/// One tap target of the options bar.
pub struct BarEntry {
    pub key: String,
    pub label: String,
    pub action: Action,
}

/// The options bar for the current context: the open request's answers
/// first, then every action of the focused context with a label.
pub fn bar_entries(model: &Model, data: &Data) -> Vec<BarEntry> {
    let mut entries = Vec::new();
    if model.overlay.is_none()
        && let Some(thread) = data.mirror(model).and_then(|m| m.stream.thread())
        && let Some(request) = transcript::open_request(thread)
    {
        for (n, label) in transcript::choices(request.details())
            .iter()
            .enumerate()
            .take(9)
        {
            entries.push(BarEntry {
                key: (n + 1).to_string(),
                label: clip(label, BAR_LABEL.min(model.size.0 / 3).max(8)),
                action: Action::Answer(n),
            });
        }
    }
    let live = contexts(model, data);
    for context in &live {
        for spec in ACTIONS.iter().filter(|s| s.context == *context) {
            let Some(label) = spec.bar else { continue };
            if entries.iter().any(|e| e.action == spec.action)
                || (spec.action == Action::Interrupt && !turn_in_flight(model, data))
                || (spec.action == Action::ToggleSide && model.screen == Screen::Empty)
                || (spec.action == Action::Compose && model.draft_key().is_none())
                || (spec.action == Action::NewTab && model.host != Host::Rex)
                || matches!(spec.action, Action::Tool(kind) if !crate::tools::available(model, data, kind))
            {
                continue;
            }
            entries.push(BarEntry {
                key: action::first_key(spec.keys),
                label: label.to_owned(),
                action: spec.action,
            });
        }
    }
    entries
}

pub fn turn_in_flight(model: &Model, data: &Data) -> bool {
    data.mirror(model)
        .and_then(|m| m.stream.thread())
        .and_then(|t| t.in_flight_turn())
        .is_some()
}

/// Places entries left to right, wrapping to new lines. Returns the line
/// count and each entry's cell range, with `y` counted from the bar's top.
fn place_bar(entries: &[BarEntry], width: u16) -> (usize, Vec<(Rect, Action)>) {
    let mut targets = Vec::new();
    let (mut x, mut y) = (0u16, 0u16);
    for entry in entries {
        let w = text_width(&entry.key) + 1 + text_width(&entry.label);
        let w = w.min(width);
        if x > 0 && x + w > width {
            x = 0;
            y += 1;
        }
        targets.push((Rect::new(x, y, w, 1), entry.action));
        x += w + 2;
    }
    (usize::from(y) + 1, targets)
}

/// A count as a terminal dimension, saturating.
fn n16(n: usize) -> u16 {
    u16::try_from(n).unwrap_or(u16::MAX)
}

pub fn text_width(text: &str) -> u16 {
    text.chars()
        .filter_map(UnicodeWidthChar::width)
        .sum::<usize>()
        .try_into()
        .unwrap_or(u16::MAX)
}

/// What a picker row opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Thread(ThreadId),
    New(String),
    /// A command of the palette: an action of the table, in its context.
    Run(Context, Action),
    /// A file to open in a tool, relative to the thread's folder.
    File(ToolKind, String),
}

pub struct PickerRow {
    pub label: String,
    pub detail: String,
    pub pick: Pick,
}

/// The picker's rows for its query: sessions with a decision waiting, a
/// new session here, the other sessions by last activity, a new session
/// in each other project, and one in a folder typed as the query.
pub fn picker_rows(model: &Model, data: &Data) -> Vec<PickerRow> {
    let query = match &model.overlay {
        Some(Overlay::Picker(p)) if p.list == List::Commands => {
            return command_rows(model, data, &p.query);
        }
        Some(Overlay::Picker(p)) if let List::Files(kind) = p.list => {
            return file_rows(model, data, kind, &p.query);
        }
        Some(Overlay::Picker(p)) => p.query.trim(),
        _ => "",
    };
    let mut rows = Vec::new();
    let empty = ShellSnapshot::default();
    let shell = data.shell().unwrap_or(&empty);
    let project_name = |root: &str| {
        shell
            .projects
            .iter()
            .find(|p| p.root == root)
            .map_or_else(|| folder_name(root), |p| p.title.clone())
    };
    // A TUI on another machine's daemon has no folder of its own there.
    if !model.home.is_empty() {
        rows.push(PickerRow {
            label: format!("+ New session in {}", project_name(&model.home)),
            detail: model.home.clone(),
            pick: Pick::New(model.home.clone()),
        });
    }
    let mut threads: Vec<_> = shell.threads.iter().filter(|t| !t.archived).collect();
    threads.sort_by_key(|t| (t.open_decisions == 0, std::cmp::Reverse(t.last_activity_at)));
    for thread in threads {
        let project = shell
            .project(thread.project)
            .map_or_else(String::new, |p| p.title.clone());
        let state = match thread.status {
            _ if thread.open_decisions > 0 => "waiting on you",
            ThreadStatus::Running => "working",
            ThreadStatus::Waiting => "waiting",
            ThreadStatus::Idle | ThreadStatus::Unknown => "idle",
        };
        let mark = if thread.open_decisions > 0 {
            "! "
        } else {
            "  "
        };
        rows.push(PickerRow {
            label: format!("{mark}{}", thread.title),
            detail: format!("{project} · {state}"),
            pick: Pick::Thread(thread.id),
        });
    }
    for project in &shell.projects {
        if project.root != model.home {
            rows.push(PickerRow {
                label: format!("+ New session in {}", project.title),
                detail: project.root.clone(),
                pick: Pick::New(project.root.clone()),
            });
        }
    }
    let lower = query.to_lowercase();
    let mut rows: Vec<PickerRow> = rows
        .into_iter()
        .filter(|r| {
            lower.is_empty()
                || r.label.to_lowercase().contains(&lower)
                || r.detail.to_lowercase().contains(&lower)
        })
        .collect();
    if query.starts_with('/') || query.starts_with('~') || query.starts_with('.') {
        rows.push(PickerRow {
            label: format!("+ New session in {query}"),
            detail: "a folder".to_owned(),
            pick: Pick::New(query.to_owned()),
        });
    }
    rows
}

/// The contexts whose actions the command palette offers: the ones that
/// work from any pane, and the task pane's.
const PALETTE: [Context; 4] = [
    Context::Panes,
    Context::Global,
    Context::Always,
    Context::Side,
];

/// The command palette's rows for its query: every action of the table
/// with a label in the options bar, once each, matched on its label, name
/// and description.
pub fn command_rows(model: &Model, data: &Data, query: &str) -> Vec<PickerRow> {
    let lower = query.trim().to_lowercase();
    let mut rows: Vec<PickerRow> = Vec::new();
    for context in PALETTE {
        for spec in ACTIONS.iter().filter(|s| s.context == context) {
            let Some(label) = spec.bar else { continue };
            if matches!(spec.action, Action::Panes | Action::Cancel)
                || matches!(spec.action, Action::Tool(kind) if !crate::tools::available(model, data, kind))
                || rows
                    .iter()
                    .any(|r| matches!(r.pick, Pick::Run(_, a) if a == spec.action))
            {
                continue;
            }
            let text = format!("{label} {} {}", spec.name, spec.description).to_lowercase();
            if !lower.is_empty() && !text.contains(&lower) {
                continue;
            }
            rows.push(PickerRow {
                label: format!("{label:<10} {:<10}", action::key_label(spec.keys)),
                detail: spec.description.to_owned(),
                pick: Pick::Run(context, spec.action),
            });
        }
    }
    rows
}

/// The picker's rows for a tool that opens a file or a link: the thread's
/// changed files or its links that match the query, then the query itself.
fn file_rows(model: &Model, data: &Data, kind: ToolKind, query: &str) -> Vec<PickerRow> {
    let query = query.trim();
    let lower = query.to_lowercase();
    let (files, found, typed) = if kind == ToolKind::Browser {
        (
            crate::tools::links(model, data),
            "in this thread",
            "open this address",
        )
    } else {
        (
            crate::tools::changed_files(model, data),
            "changed in this thread",
            "open this path",
        )
    };
    let mut rows: Vec<PickerRow> = files
        .iter()
        .filter(|f| f.to_lowercase().contains(&lower))
        .map(|f| PickerRow {
            label: f.clone(),
            detail: found.to_owned(),
            pick: Pick::File(kind, f.clone()),
        })
        .collect();
    if !query.is_empty() && !files.iter().any(|f| f == query) {
        rows.push(PickerRow {
            label: query.to_owned(),
            detail: typed.to_owned(),
            pick: Pick::File(kind, query.to_owned()),
        });
    }
    rows
}

fn folder_name(root: &str) -> String {
    std::path::Path::new(root)
        .file_name()
        .map_or_else(|| root.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// One row of the composer: the byte offset of its first character and
/// its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub text: String,
}

/// The composer's text broken into rows of at most `width` columns, and
/// the row and column of the byte offset `cursor`.
pub fn composer_wrap(text: &str, cursor: usize, width: usize) -> (Vec<Row>, (usize, usize)) {
    let width = width.max(1);
    let mut rows = vec![Row {
        start: 0,
        text: String::new(),
    }];
    let mut col = 0;
    let mut at = (0, 0);
    for (i, c) in text.char_indices() {
        if i == cursor {
            at = (rows.len() - 1, col);
        }
        if c == '\n' {
            rows.push(Row {
                start: i + 1,
                text: String::new(),
            });
            col = 0;
            continue;
        }
        let w = c.width().unwrap_or(0);
        if col + w > width {
            rows.push(Row {
                start: i,
                text: String::new(),
            });
            col = 0;
            if i == cursor {
                at = (rows.len() - 1, 0);
            }
        }
        rows.last_mut().expect("never empty").text.push(c);
        col += w;
    }
    if cursor >= text.len() {
        if col >= width {
            rows.push(Row {
                start: text.len(),
                text: String::new(),
            });
            col = 0;
        }
        at = (rows.len() - 1, col);
    }
    (rows, at)
}

/// The transcript's lines for the main pane's width.
pub fn transcript_lines(model: &Model, data: &Data, width: u16) -> Vec<Line<'static>> {
    match &model.screen {
        Screen::Empty => vec![
            Line::styled("No session open.", dim()),
            Line::styled("Press p or space, or tap sessions below,", dim()),
            Line::styled("to start or switch to one.", dim()),
        ],
        Screen::Draft { root, starting } => {
            let mut lines = vec![Line::styled(format!("A new session in {root}."), dim())];
            match starting {
                Some(prompt) => {
                    lines.push(Line::default());
                    for (n, row) in transcript::wrap(prompt, usize::from(width.saturating_sub(2)))
                        .into_iter()
                        .enumerate()
                    {
                        let prefix = if n == 0 { "› " } else { "  " };
                        lines.push(Line::styled(format!("{prefix}{row}"), bold()));
                    }
                    lines.push(Line::default());
                    lines.push(Line::styled("starting the session…", dim()));
                }
                None => lines.push(Line::styled(
                    "Write the first message below and press enter.",
                    dim(),
                )),
            }
            lines
        }
        Screen::Thread(_) => {
            if let Some(mirror) = data.mirror(model) {
                return transcript::lines(mirror, width);
            }
            let text = match data.thread.map(|v| &v.sync) {
                Some(SyncState::Failed(e)) => format!("The server refused: {e}"),
                _ => "Loading…".to_owned(),
            };
            vec![Line::styled(text, dim())]
        }
    }
}

/// The transcript's longest scroll for its height.
pub fn max_scroll(model: &Model, data: &Data, layout: &Layout) -> u16 {
    n16(transcript_lines(model, data, layout.transcript.width).len())
        .saturating_sub(layout.transcript.height)
}

/// Whether a spinner on screen needs its next frame: a working task in
/// the task pane or the task menu. Nothing else animates.
pub fn animating(model: &Model, data: &Data) -> bool {
    let shown = side_visible(model) || matches!(model.overlay, Some(Overlay::Task { .. }));
    shown && crate::tasks::working(&crate::tasks::cards(model, data))
}

pub fn render(frame: &mut Frame, model: &Model, data: &Data) {
    let layout = layout(model, data);
    if !layout.side_overlay {
        conversation(frame, model, data, &layout);
    }
    if let Some(side) = layout.side {
        crate::side::draw(frame, model, data, side);
    }
    bar(frame, model, data, &layout);
    match &model.overlay {
        Some(Overlay::Picker(picker)) => {
            if let Some(area) = layout.overlay {
                picker_box(frame, model, data, picker, area, layout.overlay_rows);
            }
        }
        Some(Overlay::Help { scroll }) => {
            if let Some(area) = layout.overlay {
                help_box(frame, model.look, *scroll, area, layout.overlay_rows);
            }
        }
        Some(Overlay::Task { card, selected }) => {
            if let Some(area) = layout.overlay {
                crate::side::draw_menu(
                    frame,
                    model,
                    data,
                    (*card, *selected),
                    (area, layout.overlay_rows),
                );
            }
        }
        Some(Overlay::Details { target, scroll }) => {
            if let Some(area) = layout.overlay {
                crate::side::draw_details(
                    frame,
                    model,
                    data,
                    (*target, *scroll),
                    (area, layout.overlay_rows),
                );
            }
        }
        None => {}
    }
    if !model.look.color {
        theme::strip_colors(frame.buffer_mut());
    }
}

/// The pane keys go to, if no overlay covers it.
pub fn focused(model: &Model) -> Option<Focus> {
    model.overlay.is_none().then_some(model.focus)
}

/// The edge of a pane: the accent when it has focus, quiet otherwise,
/// and the prefix's color while the pane prefix waits for a key.
pub fn edge(model: &Model, has_focus: bool) -> Style {
    match (has_focus, model.panes) {
        (true, true) => Badge::Pane
            .style()
            .remove_modifier(ratatui::style::Modifier::REVERSED),
        (true, false) => theme::focused_border(),
        (false, _) => theme::quiet_border(),
    }
}

/// The session's title, its project, and its state with the state's style.
fn heading(model: &Model, data: &Data) -> (String, String, String, Style) {
    let shell = data.shell();
    let (title, project) = match &model.screen {
        Screen::Empty => ("bot".to_owned(), String::new()),
        Screen::Draft { root, .. } => ("New session".to_owned(), folder_name(root)),
        Screen::Thread(id) => {
            let summary = shell.and_then(|s| s.thread(*id));
            let title = summary.map_or_else(|| "Session".to_owned(), |t| t.title.clone());
            let project = summary
                .and_then(|t| shell.and_then(|s| s.project(t.project)))
                .map_or_else(String::new, |p| p.title.clone());
            (title, project)
        }
    };
    let (state, style) = match data.status {
        Status::Connecting => ("connecting", theme::working()),
        Status::Disconnected { .. } => ("offline", theme::error()),
        Status::Connected { .. } => match model.thread().and_then(|id| shell?.thread(id)) {
            Some(t) if t.open_decisions > 0 => ("waiting on you", theme::attention()),
            Some(t) => match t.status {
                ThreadStatus::Running => ("working", theme::working()),
                ThreadStatus::Waiting => ("waiting", theme::working()),
                ThreadStatus::Idle | ThreadStatus::Unknown => ("idle", dim()),
            },
            None => ("", dim()),
        },
    };
    (title, project, state.to_owned(), style)
}

fn conversation(frame: &mut Frame, model: &Model, data: &Data, layout: &Layout) {
    let has_focus = focused(model) == Some(Focus::Transcript);
    let room = layout.transcript_box.width.saturating_sub(4);
    let (title, project, state, state_style) = heading(model, data);
    let mut left = if let Some(notice) = &model.notice {
        vec![Span::styled(
            format!(" {} ", clip(notice, room)),
            theme::error().add_modifier(ratatui::style::Modifier::BOLD),
        )]
    } else {
        let title_style = if has_focus {
            theme::accent().add_modifier(ratatui::style::Modifier::BOLD)
        } else {
            bold()
        };
        let mut spans = vec![Span::styled(
            format!(" {} ", clip(&title, room)),
            title_style,
        )];
        if !project.is_empty() {
            spans.push(Span::styled(format!("· {project} "), dim()));
        }
        spans
    };
    if has_focus && model.panes {
        left.insert(0, Span::styled(Badge::Pane.label(), Badge::Pane.style()));
    }
    let used: u16 = left.iter().map(|s| text_width(&s.content)).sum();
    let mut block = panel(model.look, false)
        .border_style(edge(model, has_focus))
        .title_top(Line::from(left));
    if model.notice.is_none()
        && !state.is_empty()
        && used + text_width(&state) + 6 <= layout.transcript_box.width
    {
        block = block
            .title_top(Line::from(Span::styled(format!(" {state} "), state_style)).right_aligned());
    }
    frame.render_widget(block, layout.transcript_box);

    let area = layout.transcript;
    let lines = transcript_lines(model, data, area.width);
    let height = usize::from(area.height);
    let scroll = usize::from(model.scroll.min(max_scroll(model, data, layout)));
    let end = lines.len().saturating_sub(scroll);
    let start = end.saturating_sub(height);
    let shown: Vec<Line> = lines[start..end].to_vec();
    frame.render_widget(Paragraph::new(shown), area);
    if scroll > 0 && area.height > 0 {
        let note = format!(" ↓ {scroll} more ");
        let w = text_width(&note).min(area.width);
        let at = Rect::new(area.x + area.width - w, area.y + area.height - 1, w, 1);
        frame.render_widget(Paragraph::new(Span::styled(note, reversed())), at);
    }
    composer(frame, model, data, layout);
}

/// What the keys typed so far wait on, as vim's showcmd: a count, an
/// operator, or a prefix such as `g`.
fn pending_keys(model: &Model) -> String {
    let mut keys = String::new();
    if let Some((operator, count)) = model.vim.operator {
        if count > 1 {
            keys.push_str(&count.to_string());
        }
        keys.push(match operator {
            crate::action::Operator::Delete => 'd',
            crate::action::Operator::Change => 'c',
            crate::action::Operator::Yank => 'y',
        });
    }
    if let Some(count) = model.vim.count {
        keys.push_str(&count.to_string());
    }
    if let Some(c) = model.vim.pending {
        keys.push(c);
    }
    keys
}

/// The agent's question the composer answers, with its numbered options.
fn answering(model: &Model, data: &Data) -> Option<String> {
    let question = model
        .answering
        .and_then(|d| crate::update::open_question(data, d))
        .filter(|d| model.thread() == Some(d.thread))?;
    let options = question
        .options
        .iter()
        .enumerate()
        .map(|(n, o)| format!("{} {o}", n + 1))
        .collect::<Vec<_>>()
        .join(" · ");
    Some(if options.is_empty() {
        format!("? {}", question.question)
    } else {
        format!("? {}  {options}", question.question)
    })
}

fn composer(frame: &mut Frame, model: &Model, data: &Data, layout: &Layout) {
    let area = layout.composer_box;
    if area.height == 0 {
        return;
    }
    let mode = match focused(model) {
        Some(Focus::Composer(mode)) => Some(mode),
        _ => None,
    };
    let mut title = Vec::new();
    if mode.is_some() && model.panes {
        title.push(Span::styled(Badge::Pane.label(), Badge::Pane.style()));
    } else if let Some(mode) = mode {
        let badge = match mode {
            Mode::Insert => Badge::Insert,
            Mode::Normal if model.vim.operator.is_some() => Badge::Pending,
            Mode::Normal => Badge::Normal,
            Mode::Visual { lines: false, .. } => Badge::Visual,
            Mode::Visual { lines: true, .. } => Badge::VisualLine,
        };
        title.push(Span::styled(badge.label(), badge.style()));
    }
    if let Some(words) = answering(model, data) {
        let used: u16 = title.iter().map(|s| text_width(&s.content)).sum();
        let room = area.width.saturating_sub(used + 6);
        title.push(Span::styled(
            format!(" {} ", clip(&words, room)),
            theme::attention(),
        ));
    }
    let mut block = panel(model.look, false)
        .border_style(edge(model, mode.is_some()))
        .title_top(Line::from(title));
    let keys = pending_keys(model);
    if mode.is_some() && !keys.is_empty() {
        block =
            block.title_top(Line::from(Span::styled(format!(" {keys} "), bold())).right_aligned());
    }
    frame.render_widget(block, area);

    let text_area = layout.composer;
    let height = usize::from(text_area.height);
    if height == 0 || text_area.width == 0 {
        return;
    }
    let draft = model.draft().cloned().unwrap_or_default();
    let width = usize::from(text_area.width.saturating_sub(2));
    let (rows, (row, col)) = composer_wrap(&draft.text, draft.cursor, width);
    let first = (row + 1).saturating_sub(height);
    let selected = match mode {
        Some(Mode::Visual { anchor, lines }) => {
            Some(selection(&draft.text, anchor, draft.cursor, lines))
        }
        _ => None,
    };
    let text_style = if mode.is_some() { Style::new() } else { dim() };
    let prompt = if mode.is_some() {
        theme::user()
    } else {
        bold()
    };
    let mut lines = Vec::new();
    for (n, row) in rows.iter().enumerate().skip(first).take(height) {
        let prefix = if n == 0 { "› " } else { "  " };
        let mut spans = vec![Span::styled(prefix, prompt)];
        match selected {
            Some(span) => {
                let mut at = row.start;
                for c in row.text.chars() {
                    let inside =
                        at >= span.start && at < span.end.max(span.start + usize::from(span.lines));
                    let style = if inside {
                        theme::selection()
                    } else {
                        text_style
                    };
                    spans.push(Span::styled(c.to_string(), style));
                    at += c.len_utf8();
                }
            }
            None => spans.push(Span::styled(row.text.clone(), text_style)),
        }
        lines.push(Line::from(spans));
    }
    if draft.text.is_empty() && mode.is_none() {
        lines = vec![Line::from(vec![
            Span::styled("› ", bold()),
            Span::styled("press i to write", dim()),
        ])];
    }
    frame.render_widget(Paragraph::new(lines), text_area);
    if let Some(mode) = mode {
        let x = text_area.x + 2 + u16::try_from(col).unwrap_or(0);
        let y = text_area.y + u16::try_from(row - first).unwrap_or(0);
        if mode == Mode::Insert {
            frame.set_cursor_position(Position::new(x, y));
        } else if text_area.contains(Position::new(x, y))
            && let Some(cell) = frame.buffer_mut().cell_mut(Position::new(x, y))
        {
            cell.set_style(reversed());
        }
    }
}

pub fn clip(text: &str, width: u16) -> String {
    let width = usize::from(width);
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width {
            out.pop();
            out.push('…');
            return out;
        }
        out.push(c);
        used += w;
    }
    out
}

fn bar(frame: &mut Frame, model: &Model, data: &Data, layout: &Layout) {
    frame.render_widget(Clear, layout.bar);
    let entries = bar_entries(model, data);
    for ((rect, _), entry) in layout.bar_targets.iter().zip(&entries) {
        let line = Line::from(vec![
            Span::styled(
                entry.key.clone(),
                theme::accent().add_modifier(ratatui::style::Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::raw(entry.label.clone()),
        ]);
        frame.render_widget(Paragraph::new(line), *rect);
    }
}

fn picker_box(
    frame: &mut Frame,
    model: &Model,
    data: &Data,
    picker: &crate::model::Picker,
    area: Rect,
    rows_area: Rect,
) {
    frame.render_widget(Clear, area);
    let block = pane(model.look)
        .border_style(theme::focused_border())
        .title(Span::styled(
            match picker.list {
                List::Sessions => " Sessions ",
                List::Commands => " Commands ",
                List::Files(ToolKind::Browser) => " Links ",
                List::Files(_) => " Files ",
            },
            theme::accent().add_modifier(ratatui::style::Modifier::BOLD),
        ));
    frame.render_widget(block, area);
    let query = Line::from(vec![
        Span::styled("› ", theme::user()),
        Span::raw(picker.query.clone()),
    ]);
    let query_area = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), 1);
    frame.render_widget(Paragraph::new(query), query_area);
    let cursor_x = query_area.x + 2 + text_width(&picker.query);
    frame.set_cursor_position(Position::new(
        cursor_x.min(query_area.right().saturating_sub(1)),
        query_area.y,
    ));
    let rows = picker_rows(model, data);
    let height = usize::from(rows_area.height);
    let first = (picker.selected + 1).saturating_sub(height);
    let mut lines = Vec::new();
    for (n, row) in rows.iter().enumerate().skip(first).take(height) {
        let mut text = row.label.clone();
        let room = usize::from(rows_area.width).saturating_sub(text.chars().count() + 2);
        if room > 4 {
            text.push_str("  ");
            text.push_str(&clip(&row.detail, u16::try_from(room).unwrap_or(0)));
        }
        let text = clip(&text, rows_area.width);
        let style = if n == picker.selected {
            theme::chosen()
        } else if row.label.starts_with('!') {
            theme::attention()
        } else {
            Style::new()
        };
        lines.push(Line::styled(text, style));
    }
    if rows.is_empty() {
        lines.push(Line::styled("nothing matches", dim()));
    }
    frame.render_widget(Paragraph::new(lines), rows_area);
}

/// The key help: every action of the table, by context, wrapped to
/// `width`. Narrow, each description goes under its keys.
pub fn help_lines(width: u16) -> Vec<Line<'static>> {
    const KEYS: usize = 12;
    let order = Context::ALL;
    let width = usize::from(width);
    let side_by_side = width >= 2 + KEYS + 24;
    let mut lines = Vec::new();
    for context in order {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::styled(
            context.title(),
            theme::accent().add_modifier(ratatui::style::Modifier::BOLD),
        ));
        for spec in ACTIONS.iter().filter(|s| s.context == context) {
            let keys = action::key_label(spec.keys);
            let indent = if side_by_side { 2 + KEYS } else { 4 };
            let mut text = transcript::wrap(spec.description, width.saturating_sub(indent));
            if side_by_side {
                let first = text.remove(0);
                lines.push(Line::from(vec![
                    Span::styled(format!("  {keys:<KEYS$}"), bold()),
                    Span::raw(first),
                ]));
            } else {
                lines.push(Line::styled(format!("  {keys}"), bold()));
            }
            for row in text {
                lines.push(Line::raw(format!("{}{row}", " ".repeat(indent))));
            }
        }
    }
    lines
}

fn help_box(frame: &mut Frame, look: Look, scroll: u16, area: Rect, inner: Rect) {
    frame.render_widget(Clear, area);
    frame.render_widget(
        pane(look)
            .border_style(theme::focused_border())
            .title(Span::styled(
                " Keys ",
                theme::accent().add_modifier(ratatui::style::Modifier::BOLD),
            )),
        area,
    );
    let lines = help_lines(inner.width);
    let skip = usize::from(scroll).min(lines.len().saturating_sub(1));
    frame.render_widget(
        Paragraph::new(lines.into_iter().skip(skip).collect::<Vec<_>>()),
        inner,
    );
}
