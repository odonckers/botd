//! The update function: the model and one event in, the next model and
//! the effects to perform out. It does no I/O.

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};

use botd_client::domain::{DecisionAnswer, DecisionId, DecisionKind, ThreadId};
use botd_client::protocol::AgentDecision;

use crate::action::{self, Action, Context, Match, Motion};
use crate::edit;
use crate::model::{
    Command, Data, Draft, DraftKey, Effect, Event, Focus, Host, List, Mode, Model, Overlay, Screen,
};
use crate::side::{Hit, MenuPick, Queued};
use crate::tasks::{Card, CardId, Target};
use crate::tools::ToolKind;
use crate::transcript;
use crate::view::{self, Pick};
use crate::vim;

/// Lines a wheel notch scrolls.
const WHEEL: u16 = 3;

/// The layers keys are looked up in, in order. The pane prefix stands
/// alone; otherwise the focused pane's layers come first and the layers
/// that work everywhere last.
pub fn contexts(model: &Model, data: &Data) -> Vec<Context> {
    if model.panes {
        return vec![Context::Panes];
    }
    let mut contexts = match &model.overlay {
        Some(Overlay::Picker(_)) => vec![Context::Picker],
        Some(Overlay::Help { .. }) => vec![Context::Help],
        Some(Overlay::Task { .. }) => vec![Context::Task],
        Some(Overlay::Details { .. }) => vec![Context::Details],
        None => match model.focus {
            Focus::Transcript => {
                let mut contexts = Vec::new();
                if open_request(model, data).is_some() {
                    contexts.push(Context::Request);
                }
                contexts.extend([Context::Transcript, Context::Global]);
                contexts
            }
            Focus::Composer(Mode::Insert) => vec![Context::ComposerInsert],
            Focus::Composer(Mode::Normal) if model.vim.operator.is_some() => {
                vec![Context::Operator, Context::Motion]
            }
            Focus::Composer(Mode::Normal) => vec![Context::ComposerNormal, Context::Motion],
            Focus::Composer(Mode::Visual { .. }) => {
                vec![Context::ComposerVisual, Context::Motion]
            }
            Focus::Side => vec![Context::Side, Context::Global],
        },
    };
    contexts.push(Context::Always);
    contexts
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
                model.focus = Focus::Composer(Mode::Insert);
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
            if model.draft_key() == Some(DraftKey::Thread(thread))
                && let Focus::Composer(Mode::Visual { anchor, .. }) = &mut model.focus
            {
                *anchor += restored.len();
            }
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
        Event::Notified(notification) => {
            model.notice = Some(crate::notify::line(&notification));
            Vec::new()
        }
        Event::Tick => {
            model.spin = model.spin.wrapping_add(1);
            Vec::new()
        }
        // A mirror change needs only `settle`, below.
        Event::Changed | Event::Key(_) | Event::Focus(_) => Vec::new(),
        Event::Mouse(mouse) => pointer(model, mouse, data),
    };
    settle(model, data);
    effects
}

/// Keeps focus, selections and scroll within what is on screen, and
/// notes the request the next frame draws.
fn settle(model: &mut Model, data: &Data) {
    see_request(model, data);
    if matches!(model.focus, Focus::Composer(_)) && model.draft_key().is_none() {
        model.focus = Focus::Transcript;
    }
    if !matches!(model.focus, Focus::Composer(Mode::Normal)) {
        model.vim.operator = None;
    }
    let text = model.draft().map(|d| d.text.clone()).unwrap_or_default();
    if let Focus::Composer(Mode::Visual { anchor, .. }) = &mut model.focus {
        let mut at = (*anchor).min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        *anchor = at;
    }
    if model.focus == Focus::Side && !view::side_visible(model) {
        model.focus = Focus::Transcript;
    }
    let rows = view::picker_rows(model, data).len();
    if let Some(Overlay::Picker(picker)) = &mut model.overlay {
        picker.selected = picker.selected.min(rows.saturating_sub(1));
    }
    // A decision that arrives or goes moves the tasks below it; the
    // selection stays on the task it was on.
    let decisions = crate::side::queue(data.shell()).len();
    if let Some(seen) = model.seen_decisions
        && model.side_selected >= seen
    {
        model.side_selected = model.side_selected + decisions - seen;
    }
    model.seen_decisions = Some(decisions);
    // An answer waits only while its question is open.
    if let Some(decision) = model.answering
        && open_question(data, decision).is_none()
    {
        model.answering = None;
    }
    let choices = crate::side::choices(model, data);
    model.side_selected = model.side_selected.min(choices.saturating_sub(1));
    // A task menu closes with its task, and keeps its selection on a row.
    if let Some(Overlay::Task { card, .. }) = model.overlay {
        match crate::tasks::card(model, data, card) {
            Some(card) => {
                let rows = crate::side::menu(model, &card, 0).len();
                if let Some(Overlay::Task { selected, .. }) = &mut model.overlay {
                    *selected = (*selected).min(rows.saturating_sub(1));
                }
            }
            None => model.overlay = None,
        }
    }
}

/// A request that just opened takes the keys from an empty composer, so
/// the number keys answer it.
fn see_request(model: &mut Model, data: &Data) {
    let open = open_request(model, data).map(botd_client::domain::Request::id);
    if open.is_some() && open != model.seen_request {
        let empty = model.draft().is_none_or(|d| d.text.is_empty());
        if matches!(model.focus, Focus::Composer(_)) && empty {
            model.focus = Focus::Transcript;
        }
        model.scroll = 0;
    }
    model.seen_request = open;
}

fn key_event(model: &mut Model, key: KeyEvent, data: &Data) -> Vec<Effect> {
    let pending = model.vim.pending.take();
    if pending.is_none() && counting(model, key) {
        return Vec::new();
    }
    for context in contexts(model, data) {
        // ^x and ^c work even after a half-typed command.
        let pending = if context == Context::Always {
            None
        } else {
            pending
        };
        match action::lookup(context, key, pending) {
            Match::Action(action) => {
                if context == Context::Panes {
                    model.panes = false;
                }
                return run(model, context, action, data);
            }
            Match::Pending(c) => {
                model.vim.pending = Some(c);
                return Vec::new();
            }
            Match::None => {}
        }
    }
    if model.panes {
        // A key the prefix does not bind only leaves it.
        model.panes = false;
        return Vec::new();
    }
    if model.vim.operator.take().is_some() || pending.is_some() {
        model.vim.count = None;
        return Vec::new();
    }
    text_input(model, key);
    Vec::new()
}

/// A digit that adds to a count in the composer's normal and visual
/// modes. `0` starts no count: it is a motion.
fn counting(model: &mut Model, key: KeyEvent) -> bool {
    let composer = matches!(model.focus, Focus::Composer(m) if m != Mode::Insert);
    let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
    match key.code {
        KeyCode::Char(d @ '0'..='9')
            if composer
                && plain
                && !model.panes
                && model.overlay.is_none()
                && (d != '0' || model.vim.count.is_some()) =>
        {
            let digit = d.to_digit(10).unwrap_or(0);
            let count = model.vim.count.unwrap_or(0);
            model.vim.count = Some(count.saturating_mul(10).saturating_add(digit).min(9999));
            true
        }
        _ => false,
    }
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
        (None, Focus::Composer(Mode::Insert)) => {
            let Some(draft) = draft_mut(model) else {
                return;
            };
            let line = |motion| edit::motion(&draft.text, draft.cursor, motion, 1);
            let to = match key.code {
                KeyCode::Char(c) if plain => {
                    draft.insert(&c.to_string());
                    None
                }
                KeyCode::Backspace => {
                    draft.backspace();
                    None
                }
                KeyCode::Delete => {
                    draft.delete();
                    None
                }
                KeyCode::Left if draft.cursor > 0 => Some(edit::prev(&draft.text, draft.cursor)),
                KeyCode::Right => Some(edit::next(&draft.text, draft.cursor)),
                KeyCode::Up => line(Motion::Up).map(|(to, _)| to),
                KeyCode::Down => line(Motion::Down).map(|(to, _)| to),
                KeyCode::Home => Some(edit::line_start(&draft.text, draft.cursor)),
                KeyCode::End => Some(edit::line_end(&draft.text, draft.cursor)),
                _ => None,
            };
            if let Some(to) = to {
                draft.cursor = to;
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
                insert_mode(model);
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

/// Focuses the composer in insert mode. What is typed until insert mode
/// ends is one change to undo.
fn insert_mode(model: &mut Model) {
    if model.focus == Focus::Composer(Mode::Insert) || model.draft_key().is_none() {
        return;
    }
    if let Some(draft) = draft_mut(model) {
        draft.snapshot();
    }
    model.focus = Focus::Composer(Mode::Insert);
}

/// Opens the picker's selected bot or session in a new Rex tab, or here
/// without Rex.
fn new_tab(model: &mut Model, data: &Data) -> Vec<Effect> {
    let Some(Overlay::Picker(picker)) = &model.overlay else {
        return Vec::new();
    };
    let selected = view::picker_rows(model, data)
        .into_iter()
        .nth(picker.selected)
        .map(|r| r.pick);
    match (selected, data.shell()) {
        (Some(Pick::Thread(id)), Some(shell)) if model.host == Host::Rex => {
            model.overlay = None;
            vec![Effect::NewTab(crate::rex::attach(shell, id))]
        }
        _ => {
            choose(model, Context::Picker, data);
            Vec::new()
        }
    }
}

/// Runs a tool for the thread on screen, or first opens the list of files
/// or links to run it on.
fn open_tool(model: &mut Model, data: &Data, kind: ToolKind) -> Vec<Effect> {
    if !crate::tools::needs_pick(model, kind) {
        return crate::tools::launch(model, data, kind, None)
            .map(Effect::Tool)
            .into_iter()
            .collect();
    }
    if crate::tools::available(model, data, kind) {
        model.overlay = Some(Overlay::Picker(crate::model::Picker {
            list: List::Files(kind),
            ..crate::model::Picker::default()
        }));
    }
    Vec::new()
}

fn run(model: &mut Model, context: Context, action: Action, data: &Data) -> Vec<Effect> {
    let typed = model.vim.count.take();
    let count = typed.unwrap_or(1);
    let count16 = u16::try_from(count).unwrap_or(u16::MAX);
    let layout = view::layout(model, data);
    match action {
        Action::Panes => {
            model.vim = crate::model::Vim::default();
            model.panes = true;
        }
        Action::FocusLeft | Action::FocusDown | Action::FocusUp | Action::FocusRight => {
            focus_toward(model, action);
        }
        Action::OpenPicker | Action::Palette => {
            model.overlay = Some(Overlay::Picker(crate::model::Picker {
                list: if action == Action::Palette {
                    List::Commands
                } else {
                    List::Sessions
                },
                ..crate::model::Picker::default()
            }));
        }
        Action::Help => model.overlay = Some(Overlay::Help { scroll: 0 }),
        Action::Quit => model.quit = true,
        Action::Close => model.overlay = None,
        Action::Details | Action::Chat | Action::Fold | Action::Unfold => {
            task_action(model, action, data);
        }
        Action::Tool(kind) => return open_tool(model, data, kind),
        Action::NewTab => return new_tab(model, data),
        Action::ToggleSide => {
            model.side_toggled = !model.side_toggled;
            if view::side_visible(model) && !view::is_wide(model) {
                model.focus = Focus::Side;
            }
        }
        Action::FocusNext => focus_next(model),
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
        Action::Compose => insert_mode(model),
        Action::Send => return send(model, data),
        Action::Leave => {
            model.focus = Focus::Transcript;
            if context == Context::Side && !view::is_wide(model) {
                model.side_toggled = false;
            }
        }
        Action::Cancel if context == Context::Panes => {}
        Action::Newline
        | Action::DeleteWordBack
        | Action::DeleteLineBack
        | Action::NormalMode
        | Action::Cancel
        | Action::Insert
        | Action::Append
        | Action::InsertStart
        | Action::AppendEnd
        | Action::OpenBelow
        | Action::OpenAbove
        | Action::Move(_)
        | Action::Operator(_)
        | Action::Lines(_)
        | Action::Object { .. }
        | Action::DeleteChar
        | Action::DeleteCharBack
        | Action::DeleteToEnd
        | Action::ChangeToEnd
        | Action::Substitute
        | Action::SubstituteLine
        | Action::YankLine
        | Action::Replace(_)
        | Action::Join
        | Action::ToggleCase
        | Action::PasteAfter
        | Action::PasteBefore
        | Action::Undo
        | Action::Redo
        | Action::Visual
        | Action::VisualLine
        | Action::SwapEnds => vim::vim(model, action, typed),
        Action::Choose => return choose_and_run(model, context, data),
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
            let len = crate::side::choices(model, data);
            model.side_selected = step(model.side_selected, len);
        }
        Context::Task => {
            let len = menu_len(model, data);
            if let Some(Overlay::Task { selected, .. }) = &mut model.overlay {
                *selected = step(*selected, len);
            }
        }
        Context::Details => {
            if let Some(Overlay::Details { target, .. }) = model.overlay {
                let len = crate::tasks::details(model, data, target, layout.overlay_rows.width)
                    .1
                    .len();
                if let Some(Overlay::Details { scroll, .. }) = &mut model.overlay {
                    let at = step(usize::from(*scroll), len);
                    *scroll = u16::try_from(at).unwrap_or(u16::MAX);
                }
            }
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

/// The agent's question with this id, while it waits for an answer.
pub fn open_question<'a>(data: &Data<'a>, decision: DecisionId) -> Option<&'a AgentDecision> {
    data.shell()?
        .agent_decisions
        .iter()
        .find(|d| d.decision == decision && d.kind == DecisionKind::Question)
}

/// An answer typed for a question: one of its options, by number or by
/// its words, or else the person's own words.
fn decision_answer(options: &[String], text: &str) -> DecisionAnswer {
    let picked = text
        .parse::<usize>()
        .ok()
        .and_then(|n| options.get(n.checked_sub(1)?))
        .or_else(|| options.iter().find(|o| o.eq_ignore_ascii_case(text)));
    match picked {
        Some(option) => DecisionAnswer::Choose {
            option: option.clone(),
        },
        None => DecisionAnswer::Text {
            text: text.to_owned(),
        },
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
            let question = model
                .answering
                .and_then(|d| open_question(data, d))
                .filter(|d| d.thread == thread);
            let command = match (answer, question) {
                (Some((request, answer)), _) => Command::Answer { request, answer },
                (None, Some(question)) => {
                    model.answering = None;
                    Command::Decide {
                        decision: question.decision,
                        answer: decision_answer(&question.options, &text),
                    }
                }
                (None, None) => Command::Message(text),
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
        Effect::Tool(_) | Effect::NewTab(_) => None,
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

/// Moves focus to the next pane: conversation, composer, task pane.
fn focus_next(model: &mut Model) {
    let side = view::side_visible(model);
    let composer = model.draft_key().is_some();
    model.focus = match model.focus {
        Focus::Transcript if composer => {
            insert_mode(model);
            model.focus
        }
        Focus::Transcript | Focus::Composer(_) if side => Focus::Side,
        _ => Focus::Transcript,
    };
    if !view::is_wide(model) && model.focus != Focus::Side {
        model.side_toggled = false;
    }
}

/// Moves focus one pane in the direction of a pane key. The task pane is
/// on the right; the conversation is above the composer.
fn focus_toward(model: &mut Model, action: Action) {
    let composer = model.draft_key().is_some();
    match (action, model.focus) {
        (Action::FocusLeft, Focus::Side) => {
            model.focus = Focus::Transcript;
            if !view::is_wide(model) {
                model.side_toggled = false;
            }
        }
        (Action::FocusRight, Focus::Transcript | Focus::Composer(_))
            if model.screen != Screen::Empty =>
        {
            if !view::side_visible(model) {
                model.side_toggled = !model.side_toggled;
            }
            model.focus = Focus::Side;
        }
        (Action::FocusUp, Focus::Composer(_)) => model.focus = Focus::Transcript,
        (Action::FocusDown, Focus::Transcript) if composer => insert_mode(model),
        _ => {}
    }
}

/// Chooses the selected row; a command of the palette runs, with the
/// effects it asks for.
fn choose_and_run(model: &mut Model, context: Context, data: &Data) -> Vec<Effect> {
    if context == Context::Picker
        && let Some(Overlay::Picker(picker)) = &model.overlay
        && let Some(pick) = view::picker_rows(model, data)
            .into_iter()
            .nth(picker.selected)
            .map(|r| r.pick)
    {
        match pick {
            Pick::Run(context, action) => {
                model.overlay = None;
                return run(model, context, action, data);
            }
            Pick::File(kind, file) => {
                let launch = crate::tools::launch(model, data, kind, Some(&file));
                model.overlay = None;
                return launch.map(Effect::Tool).into_iter().collect();
            }
            Pick::Thread(_) | Pick::New(_) => {}
        }
    }
    choose(model, context, data);
    Vec::new()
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
            let queue = crate::side::queue(data.shell());
            if let Some(&queued) = queue.get(model.side_selected) {
                open(model, Pick::Thread(queued.thread()));
                if let Queued::Agent(d) = queued
                    && d.kind == DecisionKind::Question
                {
                    model.answering = Some(d.decision);
                    insert_mode(model);
                }
            } else if let Some(card) = crate::side::selected_card(model, data) {
                model.overlay = Some(Overlay::Task {
                    card: card.id,
                    selected: 0,
                });
            }
        }
        Context::Task => {
            let Some(Overlay::Task { card, selected }) = model.overlay else {
                return;
            };
            let Some(card) = crate::tasks::card(model, data, card) else {
                return;
            };
            let Some((_, pick)) = crate::side::menu(model, &card, 0).into_iter().nth(selected)
            else {
                return;
            };
            match pick {
                MenuPick::Details => {
                    model.overlay = Some(Overlay::Details {
                        target: card.id.target(),
                        scroll: 0,
                    });
                }
                MenuPick::Chat => {
                    if let Some(thread) = card.chat {
                        chat(model, thread);
                    }
                }
                MenuPick::Open(target) => open_target(model, target),
            }
        }
        _ => {}
    }
}

/// The task pane's own actions on the task selected or open.
fn task_action(model: &mut Model, action: Action, data: &Data) {
    match action {
        Action::Details => {
            if let Some(card) = acted_card(model, data) {
                model.overlay = Some(Overlay::Details {
                    target: card.id.target(),
                    scroll: 0,
                });
            }
        }
        Action::Chat => {
            let thread = match model.overlay {
                Some(Overlay::Details { target, .. }) => details_thread(model, data, target),
                _ => acted_card(model, data).and_then(|c| c.chat),
            };
            if let Some(thread) = thread {
                chat(model, thread);
            }
        }
        Action::Fold | Action::Unfold => {
            if let Some(card) = crate::side::selected_card(model, data) {
                if action == Action::Fold {
                    model.folded.insert(card.id);
                } else {
                    model.folded.remove(&card.id);
                }
            }
        }
        _ => {}
    }
}

fn menu_len(model: &Model, data: &Data) -> usize {
    let Some(Overlay::Task { card, .. }) = model.overlay else {
        return 0;
    };
    crate::tasks::card(model, data, card).map_or(0, |c| crate::side::menu(model, &c, 0).len())
}

/// The task the keys act on: the one whose menu is open, or the one
/// selected in the pane.
fn acted_card(model: &Model, data: &Data) -> Option<Card> {
    match model.overlay {
        Some(Overlay::Task { card, .. }) => crate::tasks::card(model, data, card),
        _ => crate::side::selected_card(model, data),
    }
}

/// Opens the conversation `thread` with the composer ready.
fn chat(model: &mut Model, thread: ThreadId) {
    model.overlay = None;
    open(model, Pick::Thread(thread));
    insert_mode(model);
}

/// Opens a thread of a task: botd's own in the main pane, a subagent in
/// its details.
fn open_target(model: &mut Model, target: Target) {
    match target {
        Target::Thread(thread) => {
            model.overlay = None;
            open(model, Pick::Thread(thread));
        }
        Target::Task(task) => {
            model.overlay = Some(Overlay::Task {
                card: CardId::Task(task),
                selected: 0,
            });
        }
        Target::Agent { .. } => {
            model.overlay = Some(Overlay::Details { target, scroll: 0 });
        }
    }
}

/// The thread a details overlay's chat is in.
fn details_thread(model: &Model, data: &Data, target: Target) -> Option<ThreadId> {
    match target {
        Target::Thread(thread) | Target::Agent { thread, .. } => Some(thread),
        Target::Task(task) => crate::tasks::card(model, data, CardId::Task(task))?.chat,
    }
}

fn open(model: &mut Model, pick: Pick) {
    model.scroll = 0;
    model.answering = None;
    model.vim = crate::model::Vim::default();
    if !view::is_wide(model) {
        model.side_toggled = false;
    }
    match pick {
        Pick::Thread(id) => {
            model.screen = Screen::Thread(id);
            model.focus = Focus::Transcript;
        }
        Pick::Run(..) | Pick::File(..) => {}
        Pick::New(root) => {
            model.screen = Screen::Draft {
                root,
                starting: None,
            };
            model.focus = Focus::Transcript;
            insert_mode(model);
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
                            return choose_and_run(model, Context::Picker, data);
                        }
                    } else if !hit(area, x, y) {
                        model.overlay = None;
                    }
                    return Vec::new();
                }
                (Some(Overlay::Task { selected, .. }), Some(area)) if hit(area, x, y) => {
                    if hit(layout.overlay_rows, x, y) {
                        let height = layout.overlay_rows.height;
                        let first = crate::side::first_row((*selected, *selected), height);
                        let row = first + usize::from(y - layout.overlay_rows.y);
                        if row < menu_len(model, data) {
                            if let Some(Overlay::Task { selected, .. }) = &mut model.overlay {
                                *selected = row;
                            }
                            choose(model, Context::Task, data);
                        }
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
                tap_side(model, data, side, (x, y));
            } else if hit(layout.composer_box, x, y) {
                insert_mode(model);
            } else if hit(layout.transcript_box, x, y) {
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
                Some(Overlay::Task { .. }) => {
                    let action = if up { Action::Up } else { Action::Down };
                    movement(model, Context::Task, action, 1, data, &layout);
                }
                Some(Overlay::Help { scroll } | Overlay::Details { scroll, .. }) => {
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

/// A tap in the task pane: a decision opens its session, a task its menu,
/// and a thread of the tree opens itself.
fn tap_side(model: &mut Model, data: &Data, side: Rect, (x, y): (u16, u16)) {
    // The rows as drawn: focus changes the pane's edges, so it moves last.
    let inner = crate::side::inner(model, data, side);
    let (rows, span) = crate::side::rows(model, data, inner.width);
    let first = crate::side::first_row(span, inner.height);
    model.focus = Focus::Side;
    if !hit(inner, x, y) {
        return;
    }
    let at = first + usize::from(y - inner.y);
    let decisions = crate::side::queue(data.shell()).len();
    match rows.get(at).and_then(|r| r.hit) {
        Some(Hit::Decision(n)) => {
            model.side_selected = n;
            choose(model, Context::Side, data);
        }
        Some(Hit::Card(n)) => {
            model.side_selected = decisions + n;
            choose(model, Context::Side, data);
        }
        Some(Hit::Open(target)) => open_target(model, target),
        None => {}
    }
}

/// The same action, whatever option an answer carries.
fn same(a: Action, b: Action) -> bool {
    std::mem::discriminant(&a) == std::mem::discriminant(&b)
}
