//! The update function: the model and one event in, the next model and
//! the effects to perform out. It does no I/O.

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};

use crate::action::{self, Action, Context, Match};
use crate::model::{Command, Data, Draft, DraftKey, Effect, Event, Focus, Model, Overlay, Screen};
use crate::transcript;
use crate::view::{self, Pick};

/// Lines a wheel notch scrolls.
const WHEEL: u16 = 3;

/// The contexts keys are looked up in, in order.
pub fn contexts(model: &Model, data: &Data) -> Vec<Context> {
    match &model.overlay {
        Some(Overlay::Picker(_)) => vec![Context::Picker],
        Some(Overlay::Help { .. }) => vec![Context::Help],
        None => match model.focus {
            Focus::Transcript => {
                let mut contexts = Vec::new();
                if open_request(model, data).is_some() {
                    contexts.push(Context::Request);
                }
                contexts.extend([Context::Transcript, Context::Global]);
                contexts
            }
            Focus::Composer { insert: true } => vec![Context::ComposerInsert],
            Focus::Composer { insert: false } => vec![Context::ComposerNormal, Context::Global],
            Focus::Side => vec![Context::Side, Context::Global],
        },
    }
}

fn open_request<'a>(model: &Model, data: &Data<'a>) -> Option<&'a botd_client::domain::Request> {
    let thread = data.mirror(model)?.stream.thread()?;
    transcript::open_request(thread)
}

/// The open request, if it is the one the last frame drew with numbers.
/// A key read before the frame that shows a new request answers nothing.
fn answerable_request<'a>(
    model: &Model,
    data: &Data<'a>,
) -> Option<&'a botd_client::domain::Request> {
    open_request(model, data).filter(|r| Some(r.id()) == model.seen_request)
}

pub fn update(model: &mut Model, event: Event, data: &Data) -> Vec<Effect> {
    let effects = match event {
        Event::Resize(width, height) => {
            model.size = (width, height);
            Vec::new()
        }
        Event::Started { root, thread } => {
            if matches!(&model.screen, Screen::Draft { root: r, .. } if *r == root) {
                model.drafts.remove(&DraftKey::New(root));
                model.screen = Screen::Thread(thread);
                model.focus = Focus::Composer { insert: true };
                model.scroll = 0;
            }
            Vec::new()
        }
        Event::Failed(message) => {
            if let Screen::Draft { root, starting } = &mut model.screen
                && let Some(prompt) = starting.take()
            {
                let draft = model.drafts.entry(DraftKey::New(root.clone())).or_default();
                draft.cursor = prompt.len();
                draft.text = prompt;
            }
            model.notice = Some(message);
            Vec::new()
        }
        Event::Unsent {
            thread,
            text,
            reason,
        } => {
            let draft = model.drafts.entry(DraftKey::Thread(thread)).or_default();
            let restored = if draft.text.is_empty() {
                text
            } else {
                format!("{text}\n")
            };
            draft.text.insert_str(0, &restored);
            draft.cursor += restored.len();
            model.notice = Some(reason);
            Vec::new()
        }
        Event::Paste(text) => {
            paste(model, &text);
            Vec::new()
        }
        Event::Key(key) if key.kind != KeyEventKind::Release => {
            model.notice = None;
            key_event(model, key, data)
        }
        // A mirror change needs only `settle`, below.
        Event::Changed | Event::Key(_) => Vec::new(),
        Event::Mouse(mouse) => pointer(model, mouse, data),
    };
    settle(model, data);
    effects
}

/// Keeps focus, selections and scroll within what is on screen, and
/// notes the request the next frame draws.
fn settle(model: &mut Model, data: &Data) {
    see_request(model, data);
    if matches!(model.focus, Focus::Composer { .. }) && model.draft_key().is_none() {
        model.focus = Focus::Transcript;
    }
    if model.focus == Focus::Side && !view::side_visible(model) {
        model.focus = Focus::Transcript;
    }
    let rows = view::picker_rows(model, data).len();
    if let Some(Overlay::Picker(picker)) = &mut model.overlay {
        picker.selected = picker.selected.min(rows.saturating_sub(1));
    }
    let decisions = data.shell().map_or(0, |s| s.decisions.len());
    model.side_selected = model.side_selected.min(decisions.saturating_sub(1));
}

/// A request that just opened takes the keys from an empty composer, so
/// the number keys answer it.
fn see_request(model: &mut Model, data: &Data) {
    let open = open_request(model, data).map(botd_client::domain::Request::id);
    if open.is_some() && open != model.seen_request {
        let empty = model.draft().is_none_or(|d| d.text.is_empty());
        if matches!(model.focus, Focus::Composer { .. }) && empty {
            model.focus = Focus::Transcript;
        }
        model.scroll = 0;
    }
    model.seen_request = open;
}

fn key_event(model: &mut Model, key: KeyEvent, data: &Data) -> Vec<Effect> {
    let pending = model.vim.pending.take();
    for context in contexts(model, data) {
        match action::lookup(context, key, pending) {
            Match::Action(action) => return run(model, context, action, data),
            Match::Pending(c) => {
                model.vim.pending = Some(c);
                return Vec::new();
            }
            Match::None => {}
        }
    }
    text_input(model, key);
    Vec::new()
}

/// A key no action binds: typing, or a count.
fn text_input(model: &mut Model, key: KeyEvent) {
    let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
    match (&mut model.overlay, model.focus) {
        (Some(Overlay::Picker(picker)), _) => match key.code {
            KeyCode::Char(c) if plain => {
                picker.query.push(c);
                picker.selected = 0;
            }
            KeyCode::Backspace => {
                picker.query.pop();
                picker.selected = 0;
            }
            _ => {}
        },
        (Some(_), _) => {}
        (None, Focus::Composer { insert: true }) => {
            let Some(draft) = draft_mut(model) else {
                return;
            };
            match key.code {
                KeyCode::Char(c) if plain => draft.insert(&c.to_string()),
                KeyCode::Backspace => draft.backspace(),
                KeyCode::Delete => draft.delete(),
                KeyCode::Left => draft.left(),
                KeyCode::Right => draft.right_past_end(),
                KeyCode::Home => draft.cursor = 0,
                KeyCode::End => draft.cursor = draft.text.len(),
                _ => {}
            }
        }
        (None, _) => match key.code {
            KeyCode::Char(d @ '0'..='9') if plain && (d != '0' || model.vim.count.is_some()) => {
                let digit = d.to_digit(10).unwrap_or(0);
                let count = model.vim.count.unwrap_or(0);
                model.vim.count = Some(count.saturating_mul(10).saturating_add(digit).min(9999));
                return;
            }
            _ => {}
        },
    }
    model.vim.count = None;
}

fn paste(model: &mut Model, text: &str) {
    match &mut model.overlay {
        Some(Overlay::Picker(picker)) => {
            picker.query.push_str(text.trim());
            picker.selected = 0;
        }
        Some(_) => {}
        None => {
            if model.draft_key().is_some() {
                model.focus = Focus::Composer { insert: true };
                if let Some(draft) = draft_mut(model) {
                    draft.insert(&text.replace("\r\n", "\n"));
                }
            }
        }
    }
}

fn draft_mut(model: &mut Model) -> Option<&mut Draft> {
    let key = model.draft_key()?;
    Some(model.drafts.entry(key).or_default())
}

fn run(model: &mut Model, context: Context, action: Action, data: &Data) -> Vec<Effect> {
    let count = model.vim.count.take().unwrap_or(1);
    let count16 = u16::try_from(count).unwrap_or(u16::MAX);
    let layout = view::layout(model, data);
    match action {
        Action::OpenPicker => {
            model.overlay = Some(Overlay::Picker(crate::model::Picker::default()));
        }
        Action::Help => model.overlay = Some(Overlay::Help { scroll: 0 }),
        Action::Quit => model.quit = true,
        Action::Close => model.overlay = None,
        Action::ToggleSide => {
            model.side_toggled = !model.side_toggled;
            if view::side_visible(model) && !view::is_wide(model) {
                model.focus = Focus::Side;
            }
        }
        Action::FocusNext => {
            let side = view::side_visible(model);
            let composer = model.draft_key().is_some();
            model.focus = match model.focus {
                Focus::Transcript if composer => Focus::Composer { insert: true },
                Focus::Transcript | Focus::Composer { .. } if side => Focus::Side,
                _ => Focus::Transcript,
            };
            if !view::is_wide(model) && model.focus != Focus::Side {
                model.side_toggled = false;
            }
        }
        Action::Interrupt | Action::Answer(_) => return request_action(model, action, data),
        Action::Down | Action::Up | Action::Top | Action::Bottom => {
            movement(model, context, action, count, data, &layout);
        }
        Action::HalfDown => {
            let half = (layout.transcript.height / 2).max(1);
            model.scroll = model.scroll.saturating_sub(half.saturating_mul(count16));
        }
        Action::HalfUp => {
            let half = (layout.transcript.height / 2).max(1);
            let max = view::max_scroll(model, data, &layout);
            model.scroll = model
                .scroll
                .saturating_add(half.saturating_mul(count16))
                .min(max);
        }
        Action::Compose => {
            if model.draft_key().is_some() {
                model.focus = Focus::Composer { insert: true };
            }
        }
        Action::Send => return send(model, data),
        Action::Newline => {
            if let Some(draft) = draft_mut(model) {
                draft.insert("\n");
            }
        }
        Action::NormalMode => {
            model.focus = Focus::Composer { insert: false };
            if let Some(draft) = draft_mut(model) {
                draft.left();
            }
        }
        Action::Leave => {
            model.focus = Focus::Transcript;
            if context == Context::Side && !view::is_wide(model) {
                model.side_toggled = false;
            }
        }
        Action::Insert
        | Action::Append
        | Action::InsertStart
        | Action::AppendEnd
        | Action::Left
        | Action::Right
        | Action::WordForward
        | Action::WordBack
        | Action::LineStart
        | Action::LineEnd
        | Action::DeleteChar => edit(model, action, count),
        Action::Choose => choose(model, context, data),
    }
    Vec::new()
}

/// Interrupting the running turn, or answering the open request.
fn request_action(model: &Model, action: Action, data: &Data) -> Vec<Effect> {
    let Some(thread) = model.thread() else {
        return Vec::new();
    };
    let command = match action {
        Action::Interrupt => data
            .mirror(model)
            .and_then(|m| m.stream.thread())
            .and_then(|t| t.in_flight_turn())
            .map(|t| Command::Interrupt(t.id())),
        Action::Answer(n) => answerable_request(model, data).and_then(|request| {
            Some(Command::Answer {
                request: request.id(),
                answer: transcript::choose(request.details(), n)?,
            })
        }),
        _ => None,
    };
    command
        .map(|command| Effect::Send { thread, command })
        .into_iter()
        .collect()
}

fn movement(
    model: &mut Model,
    context: Context,
    action: Action,
    count: u32,
    data: &Data,
    layout: &view::Layout,
) {
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    let step = |at: usize, len: usize| match action {
        Action::Down => at.saturating_add(count).min(len.saturating_sub(1)),
        Action::Up => at.saturating_sub(count),
        Action::Top => 0,
        _ => len.saturating_sub(1),
    };
    match context {
        Context::Transcript => {
            let max = view::max_scroll(model, data, layout);
            let count = u16::try_from(count).unwrap_or(u16::MAX);
            model.scroll = match action {
                Action::Down => model.scroll.saturating_sub(count),
                Action::Up => model.scroll.saturating_add(count).min(max),
                Action::Top => max,
                _ => 0,
            };
        }
        Context::Side => {
            let len = data.shell().map_or(0, |s| s.decisions.len());
            model.side_selected = step(model.side_selected, len);
        }
        Context::Picker => {
            let len = view::picker_rows(model, data).len();
            if let Some(Overlay::Picker(picker)) = &mut model.overlay {
                picker.selected = step(picker.selected, len);
            }
        }
        Context::Help => {
            let len = view::help_lines(layout.overlay_rows.width).len();
            if let Some(Overlay::Help { scroll }) = &mut model.overlay {
                let at = step(usize::from(*scroll), len);
                *scroll = u16::try_from(at).unwrap_or(u16::MAX);
            }
        }
        _ => {}
    }
}

fn send(model: &mut Model, data: &Data) -> Vec<Effect> {
    let Some(draft) = model.draft() else {
        return Vec::new();
    };
    let text = draft.text.trim().to_owned();
    if text.is_empty() {
        return Vec::new();
    }
    let effect = match &mut model.screen {
        Screen::Thread(thread) => {
            let thread = *thread;
            let answer = answerable_request(model, data)
                .and_then(|r| Some((r.id(), transcript::answer_text(r.details(), &text)?)));
            let command = match answer {
                Some((request, answer)) => Command::Answer { request, answer },
                None => Command::Message(text),
            };
            Effect::Send { thread, command }
        }
        Screen::Draft { root, starting } => {
            *starting = Some(text.clone());
            Effect::Start {
                root: root.clone(),
                title: title_from(&text),
                prompt: text,
            }
        }
        Screen::Empty => return Vec::new(),
    };
    if let Some(key) = match &effect {
        Effect::Start { root, .. } => Some(DraftKey::New(root.clone())),
        Effect::Send { thread, .. } => Some(DraftKey::Thread(*thread)),
    } {
        model.drafts.remove(&key);
    }
    model.scroll = 0;
    vec![effect]
}

/// The first line of a prompt, cut to a title's length.
pub fn title_from(prompt: &str) -> String {
    const MAX: usize = 60;
    let line = prompt.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return "New session".to_owned();
    }
    match line.char_indices().nth(MAX) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line.to_owned(),
    }
}

fn edit(model: &mut Model, action: Action, count: u32) {
    let Some(draft) = draft_mut(model) else {
        return;
    };
    let mut insert = false;
    for _ in 0..count.max(1) {
        match action {
            Action::Insert => insert = true,
            Action::Append => {
                draft.right_past_end();
                insert = true;
            }
            Action::InsertStart => {
                draft.cursor = 0;
                insert = true;
            }
            Action::AppendEnd => {
                draft.cursor = draft.text.len();
                insert = true;
            }
            Action::Left => draft.left(),
            Action::Right => draft.right(),
            Action::WordForward => draft.word_forward(),
            Action::WordBack => draft.word_back(),
            Action::LineStart => draft.cursor = 0,
            Action::LineEnd => draft.cursor = draft.last_char(),
            Action::DeleteChar => {
                draft.delete();
                draft.cursor = draft.cursor.min(draft.last_char());
            }
            _ => {}
        }
        if insert {
            break;
        }
    }
    if insert {
        model.focus = Focus::Composer { insert: true };
    }
}

fn choose(model: &mut Model, context: Context, data: &Data) {
    match context {
        Context::Picker => {
            let Some(Overlay::Picker(picker)) = &model.overlay else {
                return;
            };
            let Some(row) = view::picker_rows(model, data)
                .into_iter()
                .nth(picker.selected)
            else {
                return;
            };
            model.overlay = None;
            open(model, row.pick);
        }
        Context::Side => {
            if let Some(decision) = data
                .shell()
                .and_then(|s| s.decisions.get(model.side_selected))
            {
                open(model, Pick::Thread(decision.thread));
            }
        }
        _ => {}
    }
}

fn open(model: &mut Model, pick: Pick) {
    model.scroll = 0;
    model.vim = crate::model::Vim::default();
    if !view::is_wide(model) {
        model.side_toggled = false;
    }
    match pick {
        Pick::Thread(id) => {
            model.screen = Screen::Thread(id);
            model.focus = Focus::Transcript;
        }
        Pick::New(root) => {
            model.screen = Screen::Draft {
                root,
                starting: None,
            };
            model.focus = Focus::Composer { insert: true };
        }
    }
}

fn hit(rect: Rect, x: u16, y: u16) -> bool {
    rect.contains(Position::new(x, y))
}

fn pointer(model: &mut Model, mouse: MouseEvent, data: &Data) -> Vec<Effect> {
    let layout = view::layout(model, data);
    let (x, y) = (mouse.column, mouse.row);
    match mouse.kind {
        MouseEventKind::Down(MouseButton::Left) => {
            model.notice = None;
            if let Some((_, action)) = layout.bar_targets.iter().find(|(r, _)| hit(*r, x, y)) {
                let context = contexts(model, data)
                    .into_iter()
                    .find(|c| {
                        action::ACTIONS
                            .iter()
                            .any(|s| s.context == *c && same(s.action, *action))
                    })
                    .unwrap_or(Context::Global);
                return run(model, context, *action, data);
            }
            match (&model.overlay, layout.overlay) {
                (Some(Overlay::Picker(picker)), Some(area)) => {
                    if hit(layout.overlay_rows, x, y) {
                        let height = usize::from(layout.overlay_rows.height);
                        let first = (picker.selected + 1).saturating_sub(height);
                        let row = first + usize::from(y - layout.overlay_rows.y);
                        if row < view::picker_rows(model, data).len() {
                            if let Some(Overlay::Picker(picker)) = &mut model.overlay {
                                picker.selected = row;
                            }
                            choose(model, Context::Picker, data);
                        }
                    } else if !hit(area, x, y) {
                        model.overlay = None;
                    }
                    return Vec::new();
                }
                (Some(_), Some(area)) => {
                    if !hit(area, x, y) {
                        model.overlay = None;
                    }
                    return Vec::new();
                }
                _ => {}
            }
            if let Some(side) = layout.side.filter(|r| hit(*r, x, y)) {
                model.focus = Focus::Side;
                // Decision rows follow the heading line.
                let top = view::side_rows(side, layout.side_overlay).y;
                let row = usize::from(y.saturating_sub(top));
                let decisions = data.shell().map_or(0, |s| s.decisions.len());
                if (1..=decisions).contains(&row) {
                    model.side_selected = row - 1;
                    choose(model, Context::Side, data);
                }
            } else if hit(layout.composer, x, y) {
                model.focus = Focus::Composer { insert: true };
            } else if hit(layout.transcript, x, y) {
                model.focus = Focus::Transcript;
            }
        }
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
            let up = mouse.kind == MouseEventKind::ScrollUp;
            match &mut model.overlay {
                Some(Overlay::Picker(_)) => {
                    let action = if up { Action::Up } else { Action::Down };
                    movement(model, Context::Picker, action, 1, data, &layout);
                }
                Some(Overlay::Help { scroll }) => {
                    *scroll = if up {
                        scroll.saturating_sub(WHEEL)
                    } else {
                        scroll.saturating_add(WHEEL)
                    };
                }
                None => {
                    let max = view::max_scroll(model, data, &layout);
                    model.scroll = if up {
                        model.scroll.saturating_add(WHEEL).min(max)
                    } else {
                        model.scroll.saturating_sub(WHEEL)
                    };
                }
            }
        }
        _ => {}
    }
    Vec::new()
}

/// The same action, whatever option an answer carries.
fn same(a: Action, b: Action) -> bool {
    std::mem::discriminant(&a) == std::mem::discriminant(&b)
}

impl Draft {
    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    fn backspace(&mut self) {
        if let Some((at, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.text.replace_range(at..self.cursor, "");
            self.cursor = at;
        }
    }

    fn delete(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.text
                .replace_range(self.cursor..self.cursor + c.len_utf8(), "");
        }
    }

    fn left(&mut self) {
        if let Some((at, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.cursor = at;
        }
    }

    /// Right, stopping on the last character as vim's normal mode does.
    fn right(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next()
            && self.cursor + c.len_utf8() < self.text.len()
        {
            self.cursor += c.len_utf8();
        }
    }

    fn right_past_end(&mut self) {
        if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }

    fn last_char(&self) -> usize {
        self.text.char_indices().next_back().map_or(0, |(at, _)| at)
    }

    fn word_forward(&mut self) {
        let rest = &self.text[self.cursor..];
        let word_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let next = rest[word_end..]
            .find(|c: char| !c.is_whitespace())
            .map_or(rest.len(), |n| word_end + n);
        self.cursor = (self.cursor + next).min(self.last_char());
    }

    fn word_back(&mut self) {
        let before = self.text[..self.cursor].trim_end();
        self.cursor = before
            .char_indices()
            .rfind(|(_, c)| c.is_whitespace())
            .map_or(0, |(at, c)| at + c.len_utf8());
    }
}
