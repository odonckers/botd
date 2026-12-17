//! Layout and drawing. Both are functions of the model and the mirrors:
//! the update function hit-tests pointer events against the same layout
//! the frame is drawn from.

use botd_client::domain::{FileChangeKind, ItemContent, PermissionMode, ProviderContent, ThreadId};
use botd_client::protocol::{ShellSnapshot, ThreadStatus};
use botd_client::{Status, SyncState};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use unicode_width::UnicodeWidthChar;

use crate::action::{self, ACTIONS, Action, Context};
use crate::model::{Data, Focus, Model, Overlay, Screen};
use crate::transcript;
use crate::update::contexts;

/// From this width the task pane sits beside the conversation.
pub const WIDE: u16 = 80;
const SIDE_WIDTH: u16 = 32;
const COMPOSER_MAX_LINES: u16 = 6;
/// The longest answer label in the options bar, which at narrow widths is
/// a third of the width. The conversation shows it whole.
const BAR_LABEL: u16 = 24;

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

fn reversed() -> Style {
    Style::new().add_modifier(Modifier::REVERSED)
}

/// Where everything is for the model's size.
#[derive(Debug, Default)]
pub struct Layout {
    pub header: Rect,
    pub transcript: Rect,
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

pub fn layout(model: &Model, data: &Data) -> Layout {
    let (width, height) = model.size;
    let entries = bar_entries(model, data);
    let (bar_lines, targets) = place_bar(&entries, width);
    // Every entry stays reachable: the bar takes the lines it needs, up to
    // half the screen.
    let bar_height = n16(bar_lines).clamp(1, (height / 2).max(1)).min(height);
    let bar = Rect::new(0, height - bar_height, width, bar_height);
    let body = Rect::new(0, 0, width, height - bar_height);

    let wide = is_wide(model);
    let side_open = side_visible(model);
    let (main, side) = if wide && side_open {
        let side_width = SIDE_WIDTH.min(width / 2);
        (
            Rect::new(0, 0, width - side_width, body.height),
            Some(Rect::new(width - side_width, 0, side_width, body.height)),
        )
    } else if side_open {
        (body, Some(body))
    } else {
        (body, None)
    };

    let header = Rect::new(main.x, main.y, main.width, 1.min(main.height));
    let composer_lines = model.draft_key().map_or(0, |_| {
        let text = model.draft().map_or("", |d| d.text.as_str());
        n16(
            composer_wrap(text, 0, usize::from(main.width.saturating_sub(2)))
                .0
                .len(),
        )
    });
    let composer_height = if composer_lines == 0 {
        0
    } else {
        (composer_lines.min(COMPOSER_MAX_LINES) + 1).min(main.height.saturating_sub(2))
    };
    let transcript_height = main.height.saturating_sub(1 + composer_height);
    let transcript = Rect::new(main.x, main.y + 1, main.width, transcript_height);
    let composer = Rect::new(
        main.x,
        main.y + 1 + transcript_height,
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
        Some(Overlay::Help { .. }) => {
            let box_ = centered(body, 72, body.height);
            let inner = Rect::new(
                box_.x + 1,
                box_.y + 1,
                box_.width.saturating_sub(2),
                box_.height.saturating_sub(2),
            );
            (Some(box_), inner)
        }
    };
    Layout {
        header,
        transcript,
        composer,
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

fn text_width(text: &str) -> u16 {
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
    rows.push(PickerRow {
        label: format!("+ New session in {}", project_name(&model.home)),
        detail: model.home.clone(),
        pick: Pick::New(model.home.clone()),
    });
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

fn folder_name(root: &str) -> String {
    std::path::Path::new(root)
        .file_name()
        .map_or_else(|| root.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// The composer's text broken into rows of at most `width` columns, and
/// the row and column of the byte offset `cursor`.
pub fn composer_wrap(text: &str, cursor: usize, width: usize) -> (Vec<String>, (usize, usize)) {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    let mut col = 0;
    let mut at = (0, 0);
    for (i, c) in text.char_indices() {
        if i == cursor {
            at = (rows.len() - 1, col);
        }
        if c == '\n' {
            rows.push(String::new());
            col = 0;
            continue;
        }
        let w = c.width().unwrap_or(0);
        if col + w > width {
            rows.push(String::new());
            col = 0;
            if i == cursor {
                at = (rows.len() - 1, 0);
            }
        }
        rows.last_mut().expect("never empty").push(c);
        col += w;
    }
    if cursor >= text.len() {
        if col >= width {
            rows.push(String::new());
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

pub fn render(frame: &mut Frame, model: &Model, data: &Data) {
    let layout = layout(model, data);
    header(frame, model, data, layout.header);
    if !layout.side_overlay {
        conversation(frame, model, data, &layout);
    }
    if let Some(side) = layout.side {
        side_pane(frame, model, data, side, layout.side_overlay);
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
                help_box(frame, *scroll, area, layout.overlay_rows);
            }
        }
        None => {}
    }
}

fn header(frame: &mut Frame, model: &Model, data: &Data, area: Rect) {
    if let Some(notice) = &model.notice {
        frame.render_widget(Paragraph::new(Line::styled(notice.clone(), bold())), area);
        return;
    }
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
    let state = match data.status {
        Status::Connecting => "connecting".to_owned(),
        Status::Disconnected { .. } => "offline".to_owned(),
        Status::Connected { .. } => match model.thread().and_then(|id| shell?.thread(id)) {
            Some(t) if t.open_decisions > 0 => "waiting on you".to_owned(),
            Some(t) => match t.status {
                ThreadStatus::Running => "working".to_owned(),
                ThreadStatus::Waiting => "waiting".to_owned(),
                ThreadStatus::Idle | ThreadStatus::Unknown => "idle".to_owned(),
            },
            None => String::new(),
        },
    };
    let mut spans = vec![Span::styled(title, bold())];
    if !project.is_empty() {
        spans.push(Span::styled(format!(" · {project}"), dim()));
    }
    let used: u16 = spans.iter().map(|s| text_width(&s.content)).sum();
    let room = area.width.saturating_sub(used);
    let state_width = text_width(&state);
    if !state.is_empty() && room > state_width + 1 {
        spans.push(Span::raw(" ".repeat(usize::from(room - state_width))));
        spans.push(Span::styled(state, dim()));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn conversation(frame: &mut Frame, model: &Model, data: &Data, layout: &Layout) {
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
    composer(frame, model, layout.composer);
}

fn composer(frame: &mut Frame, model: &Model, area: Rect) {
    if area.height == 0 {
        return;
    }
    let focused = match model.focus {
        Focus::Composer { insert } if model.overlay.is_none() => Some(insert),
        _ => None,
    };
    let mode = match focused {
        Some(true) => " insert ",
        Some(false) => " normal ",
        None => "",
    };
    let rule_width = usize::from(area.width).saturating_sub(mode.len() + 2);
    let rule = Line::from(vec![
        Span::styled("─".repeat(2), dim()),
        Span::styled(mode, bold()),
        Span::styled("─".repeat(rule_width), dim()),
    ]);
    frame.render_widget(
        Paragraph::new(rule),
        Rect::new(area.x, area.y, area.width, 1),
    );
    let height = usize::from(area.height - 1);
    if height == 0 {
        return;
    }
    let draft = model.draft().cloned().unwrap_or_default();
    let width = usize::from(area.width.saturating_sub(2));
    let (rows, (row, col)) = composer_wrap(&draft.text, draft.cursor, width);
    let first = (row + 1).saturating_sub(height);
    let mut lines = Vec::new();
    for (n, text) in rows.iter().enumerate().skip(first).take(height) {
        let prefix = if n == 0 { "› " } else { "  " };
        let style = if focused.is_some() {
            Style::new()
        } else {
            dim()
        };
        lines.push(Line::from(vec![
            Span::styled(prefix, bold()),
            Span::styled(text.clone(), style),
        ]));
    }
    if draft.text.is_empty() && focused.is_none() {
        lines = vec![Line::from(vec![
            Span::styled("› ", bold()),
            Span::styled("press i to write", dim()),
        ])];
    }
    let text_area = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
    frame.render_widget(Paragraph::new(lines), text_area);
    if let Some(insert) = focused {
        let x = area.x + 2 + u16::try_from(col).unwrap_or(0);
        let y = text_area.y + u16::try_from(row - first).unwrap_or(0);
        if insert {
            frame.set_cursor_position(Position::new(x, y));
        } else if let Some(cell) = frame.buffer_mut().cell_mut(Position::new(x, y)) {
            cell.set_style(reversed());
        }
    }
}

/// The task pane's rows: decisions waiting, then what the session changed,
/// then the session's settings.
pub fn side_lines(model: &Model, data: &Data, width: u16) -> Vec<Line<'static>> {
    let mut lines = vec![Line::styled("Decisions", bold())];
    let empty = ShellSnapshot::default();
    let shell = data.shell().unwrap_or(&empty);
    if shell.decisions.is_empty() {
        lines.push(Line::styled("  none waiting", dim()));
    }
    let focused = model.focus == Focus::Side && model.overlay.is_none();
    for (n, decision) in shell.decisions.iter().enumerate() {
        let thread = shell
            .thread(decision.thread)
            .map_or("?", |t| t.title.as_str());
        let text = clip(&format!("! {thread}"), width);
        let style = if focused && n == model.side_selected {
            reversed()
        } else {
            Style::new()
        };
        lines.push(Line::styled(text, style));
    }
    lines.push(Line::default());
    lines.push(Line::styled("Changed files", bold()));
    let mut files: Vec<(String, FileChangeKind)> = Vec::new();
    if let Some(thread) = data.mirror(model).and_then(|m| m.stream.thread()) {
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
    }
    if files.is_empty() {
        lines.push(Line::styled("  none yet", dim()));
    }
    for (path, kind) in files {
        let mark = match kind {
            FileChangeKind::Add => "A",
            FileChangeKind::Modify => "M",
            FileChangeKind::Delete => "D",
        };
        lines.push(Line::raw(clip(&format!("{mark} {path}"), width)));
    }
    if let Some(summary) = model.thread().and_then(|id| shell.thread(id)) {
        lines.push(Line::default());
        lines.push(Line::styled("Session", bold()));
        if let Some(project) = shell.project(summary.project) {
            lines.push(Line::styled(clip(&project.root, width), dim()));
        }
        lines.push(Line::styled(
            clip(
                &format!("{} · {}", summary.provider.0, summary.model.model.0),
                width,
            ),
            dim(),
        ));
        let mode = match summary.permission_mode {
            PermissionMode::ApprovalRequired => "approval required",
            PermissionMode::AutoAcceptEdits => "accepts edits",
            PermissionMode::Auto => "auto",
            PermissionMode::FullAccess => "full access",
        };
        lines.push(Line::styled(clip(mode, width), dim()));
        lines.push(Line::styled(format!("turns: {}", summary.turns), dim()));
    }
    lines
}

fn clip(text: &str, width: u16) -> String {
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

fn side_block(overlay: bool) -> Block<'static> {
    if overlay {
        Block::new()
            .borders(Borders::TOP)
            .title(Span::styled(" Tasks ", bold()))
    } else {
        Block::new().borders(Borders::LEFT)
    }
}

/// Where the task pane's rows, [`side_lines`], are drawn inside `area`.
pub fn side_rows(area: Rect, overlay: bool) -> Rect {
    let inner = side_block(overlay).inner(area);
    Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(1),
        inner.height,
    )
}

fn side_pane(frame: &mut Frame, model: &Model, data: &Data, area: Rect, overlay: bool) {
    frame.render_widget(Clear, area);
    frame.render_widget(side_block(overlay), area);
    let rows = side_rows(area, overlay);
    frame.render_widget(Paragraph::new(side_lines(model, data, rows.width)), rows);
}

fn bar(frame: &mut Frame, model: &Model, data: &Data, layout: &Layout) {
    frame.render_widget(Clear, layout.bar);
    let entries = bar_entries(model, data);
    for ((rect, _), entry) in layout.bar_targets.iter().zip(&entries) {
        let line = Line::from(vec![
            Span::styled(entry.key.clone(), reversed()),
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
    let block = Block::bordered().title(Span::styled(" Sessions ", bold()));
    frame.render_widget(block, area);
    let query = Line::from(vec![
        Span::styled("› ", bold()),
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
            reversed()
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
    let order = [
        Context::Global,
        Context::Transcript,
        Context::Request,
        Context::ComposerInsert,
        Context::ComposerNormal,
        Context::Side,
        Context::Picker,
        Context::Help,
    ];
    let width = usize::from(width);
    let side_by_side = width >= 2 + KEYS + 24;
    let mut lines = Vec::new();
    for context in order {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::styled(context.title(), bold()));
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

fn help_box(frame: &mut Frame, scroll: u16, area: Rect, inner: Rect) {
    frame.render_widget(Clear, area);
    frame.render_widget(
        Block::bordered().title(Span::styled(" Keys ", bold())),
        area,
    );
    let lines = help_lines(inner.width);
    let skip = usize::from(scroll).min(lines.len().saturating_sub(1));
    frame.render_widget(
        Paragraph::new(lines.into_iter().skip(skip).collect::<Vec<_>>()),
        inner,
    );
}
