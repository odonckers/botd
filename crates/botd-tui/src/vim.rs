//! The composer's vim: the actions of insert, normal and visual mode, an
//! operator waiting for its motion, and the register they share.

use crate::action::{Action, Motion, Operator};
use crate::edit::{self, Span};
use crate::model::{Draft, Focus, Mode, Model, Register};

/// The text a visual selection covers.
pub fn selection(text: &str, anchor: usize, cursor: usize, lines: bool) -> Span {
    if lines {
        edit::lines(text, anchor.min(cursor), anchor.max(cursor))
    } else {
        edit::reach(text, anchor, cursor, edit::Reach::Inclusive)
    }
}

/// `count` characters from the cursor, staying on its line.
fn chars_after(text: &str, from: usize, count: usize) -> Span {
    let end = edit::line_end(text, from);
    let mut to = from;
    for _ in 0..count {
        if to < end {
            to = edit::next(text, to);
        }
    }
    Span {
        start: from,
        end: to,
        lines: false,
    }
}

/// `count` lines from the cursor's down, or to the last line.
fn lines_down(text: &str, from: usize, count: usize) -> Span {
    let to = if count > 1 {
        edit::motion(text, from, Motion::Down, count - 1).map_or(text.len(), |(to, _)| to)
    } else {
        from
    };
    edit::lines(text, from, to)
}

/// What an operator does to a span: the mode the composer is in after.
fn operate(draft: &mut Draft, register: &mut Register, operator: Operator, span: Span) -> Mode {
    match operator {
        Operator::Yank => {
            *register = Register {
                text: draft.text[span.start..span.end].to_owned(),
                lines: span.lines,
            };
            if !span.lines {
                draft.cursor = span.start;
            }
            draft.cursor = edit::rest(&draft.text, draft.cursor);
            Mode::Normal
        }
        Operator::Delete => {
            draft.snapshot();
            *register = draft.cut(span);
            draft.cursor = edit::rest(&draft.text, draft.cursor);
            Mode::Normal
        }
        Operator::Change => {
            draft.snapshot();
            if span.lines {
                // The lines empty out but stay, and insert starts there.
                *register = Register {
                    text: draft.text[span.start..span.end].to_owned(),
                    lines: true,
                };
                draft.text.replace_range(span.start..span.end, "");
                draft.cursor = span.start;
            } else {
                *register = draft.cut(span);
            }
            Mode::Insert
        }
    }
}

/// An editing action in the composer. The draft is taken out of the model
/// while it changes, so the register and focus can change beside it.
pub fn vim(model: &mut Model, action: Action, count: Option<u32>) {
    let Focus::Composer(mode) = model.focus else {
        return;
    };
    let operator = model.vim.operator.take();
    let Some(key) = model.draft_key() else {
        return;
    };
    let mut draft = model.drafts.remove(&key).unwrap_or_default();
    let mut register = std::mem::take(&mut model.register);
    // A count before G names a line, as gg does.
    let action = match (action, count) {
        (Action::Move(Motion::Bottom), Some(_)) => Action::Move(Motion::Top),
        _ => action,
    };
    let column = draft.column.take();
    if let Action::Move(Motion::Down | Motion::Up) = action
        && operator.is_none()
    {
        draft.column = Some(column.unwrap_or_else(|| edit::column(&draft.text, draft.cursor)));
    }
    let count = count.unwrap_or(1);
    let next = edit_draft(&mut draft, &mut register, mode, operator, action, count);
    if action == Action::Move(Motion::LineEnd) && operator.is_none() {
        draft.column = Some(usize::MAX);
    }
    model.register = register;
    match next {
        Next::Mode(Mode::Insert) if mode != Mode::Insert => {
            model.focus = Focus::Composer(Mode::Insert);
        }
        Next::Mode(Mode::Normal) if mode == Mode::Insert => {
            // Typing that changed nothing leaves nothing to undo.
            if draft
                .undo
                .last()
                .is_some_and(|(text, _)| *text == draft.text)
            {
                draft.undo.pop();
            }
            model.focus = Focus::Composer(Mode::Normal);
        }
        Next::Mode(next) => model.focus = Focus::Composer(next),
        Next::Operator(op) => model.vim.operator = Some((op, count)),
    }
    model.drafts.insert(key, draft);
}

enum Next {
    Mode(Mode),
    /// An operator waits for its motion or object.
    Operator(Operator),
}

fn edit_draft(
    draft: &mut Draft,
    register: &mut Register,
    mode: Mode,
    operator: Option<(Operator, u32)>,
    action: Action,
    count: u32,
) -> Next {
    let n = usize::try_from(count).unwrap_or(usize::MAX).max(1);
    match mode {
        Mode::Insert => insert(draft, action),
        Mode::Normal => normal(draft, register, operator, action, n),
        Mode::Visual { anchor, lines } => visual(draft, register, anchor, lines, action, n),
    }
}

/// The few actions insert mode binds besides typing.
fn insert(draft: &mut Draft, action: Action) -> Next {
    let cursor = draft.cursor;
    match action {
        Action::Newline => draft.insert("\n"),
        Action::DeleteWordBack | Action::DeleteLineBack => {
            let start = edit::line_start(&draft.text, cursor);
            let from = match action {
                _ if cursor == start => edit::prev(&draft.text, cursor),
                Action::DeleteLineBack => start,
                _ => edit::motion(&draft.text, cursor, Motion::WordBack, 1)
                    .map_or(start, |(to, _)| to.max(start)),
            };
            draft.text.replace_range(from..cursor, "");
            draft.cursor = from;
        }
        Action::NormalMode => {
            if cursor > edit::line_start(&draft.text, cursor) {
                draft.cursor = edit::prev(&draft.text, cursor);
            }
            return Next::Mode(Mode::Normal);
        }

        _ => {}
    }
    Next::Mode(Mode::Insert)
}

fn normal(
    draft: &mut Draft,
    register: &mut Register,
    operator: Option<(Operator, u32)>,
    action: Action,
    n: usize,
) -> Next {
    let cursor = draft.cursor;
    let stay = Next::Mode(Mode::Normal);
    match action {
        Action::Move(motion) => return moved(draft, register, operator, motion, n),
        Action::Operator(op) => return Next::Operator(op),
        Action::Lines(op) => {
            let total = operator.map_or(n, |(_, c)| n.saturating_mul(c.max(1) as usize));
            if operator.map(|(o, _)| o) == Some(op) {
                let span = lines_down(&draft.text, cursor, total);
                return Next::Mode(operate(draft, register, op, span));
            }
        }
        Action::Object { around, kind } => {
            if let Some((op, _)) = operator
                && let Some(span) = edit::object(&draft.text, cursor, around, kind)
            {
                return Next::Mode(operate(draft, register, op, span));
            }
        }
        Action::Insert
        | Action::Append
        | Action::InsertStart
        | Action::AppendEnd
        | Action::OpenBelow
        | Action::OpenAbove => {
            draft.snapshot();
            enter_insert(draft, action);
            return Next::Mode(Mode::Insert);
        }
        Action::DeleteChar
        | Action::Substitute
        | Action::DeleteCharBack
        | Action::DeleteToEnd
        | Action::ChangeToEnd
        | Action::SubstituteLine
        | Action::YankLine => {
            if let Some(span) = shorthand_span(&draft.text, cursor, action, n) {
                let op = match action {
                    Action::DeleteChar | Action::DeleteCharBack | Action::DeleteToEnd => {
                        Operator::Delete
                    }
                    Action::YankLine => Operator::Yank,
                    _ => Operator::Change,
                };
                return Next::Mode(operate(draft, register, op, span));
            }
        }
        Action::Replace(c) => {
            draft.snapshot();
            if !draft.replace(c, n) {
                draft.undo.pop();
            }
        }
        Action::Join => {
            if edit::line_end(&draft.text, cursor) < draft.text.len() {
                draft.snapshot();
                draft.join(n.max(2));
            }
        }
        Action::ToggleCase => {
            let span = chars_after(&draft.text, cursor, n);
            if span.start < span.end {
                draft.snapshot();
                let end = draft.toggle_case(span.start, span.end);
                draft.cursor = edit::rest(&draft.text, end);
            }
        }
        Action::PasteAfter | Action::PasteBefore => {
            if !register.text.is_empty() || register.lines {
                draft.snapshot();
                draft.put(register, action == Action::PasteAfter, n);
                draft.cursor = edit::rest(&draft.text, draft.cursor);
            }
        }
        Action::Undo => (0..n).for_each(|_| draft.undo()),
        Action::Redo => (0..n).for_each(|_| draft.redo()),
        Action::Visual | Action::VisualLine => {
            return Next::Mode(Mode::Visual {
                anchor: cursor,
                lines: action == Action::VisualLine,
            });
        }

        _ => {}
    }
    stay
}

fn visual(
    draft: &mut Draft,
    register: &mut Register,
    anchor: usize,
    lines: bool,
    action: Action,
    n: usize,
) -> Next {
    let cursor = draft.cursor;
    let span = selection(&draft.text, anchor, cursor, lines);
    match action {
        Action::Move(motion) => {
            if let Some((to, _)) = step(draft, motion, n) {
                draft.cursor = edit::rest(&draft.text, to);
            }
        }
        Action::Object { around, kind } => {
            if let Some(object) = edit::object(&draft.text, cursor, around, kind) {
                let last = if object.end > object.start {
                    edit::prev(&draft.text, object.end)
                } else {
                    object.start
                };
                draft.cursor = edit::rest(&draft.text, last);
                return Next::Mode(Mode::Visual {
                    anchor: object.start,
                    lines: lines || object.lines,
                });
            }
        }
        Action::Operator(op) => return Next::Mode(operate(draft, register, op, span)),
        Action::PasteAfter => {
            draft.snapshot();
            let pasted = register.clone();
            *register = draft.cut(span);
            let at_end = draft.cursor >= draft.text.len() && !draft.text.is_empty();
            draft.put(&pasted, at_end, 1);
            draft.cursor = edit::rest(&draft.text, draft.cursor);
            return Next::Mode(Mode::Normal);
        }
        Action::Join => {
            draft.snapshot();
            draft.cursor = span.start;
            let joined = draft.text[span.start..span.end].matches('\n').count() + 1;
            draft.join(joined.max(2));
            return Next::Mode(Mode::Normal);
        }
        Action::ToggleCase => {
            draft.snapshot();
            draft.toggle_case(span.start, span.end);
            draft.cursor = edit::rest(&draft.text, span.start);
            return Next::Mode(Mode::Normal);
        }
        Action::SwapEnds => {
            draft.cursor = anchor;
            return Next::Mode(Mode::Visual {
                anchor: cursor,
                lines,
            });
        }
        Action::Visual | Action::VisualLine => {
            let want = action == Action::VisualLine;
            return Next::Mode(if want == lines {
                Mode::Normal
            } else {
                Mode::Visual {
                    anchor,
                    lines: want,
                }
            });
        }
        Action::Cancel => return Next::Mode(Mode::Normal),
        _ => {}
    }

    Next::Mode(Mode::Visual { anchor, lines })
}

/// A motion in normal mode: it moves the cursor, or with an operator
/// waiting, bounds the text the operator takes.
fn moved(
    draft: &mut Draft,
    register: &mut Register,
    operator: Option<(Operator, u32)>,
    motion: Motion,
    n: usize,
) -> Next {
    let cursor = draft.cursor;
    let total = operator.map_or(n, |(_, c)| n.saturating_mul(c.max(1) as usize));
    let Some((to, reach)) = step(draft, motion, total) else {
        return Next::Mode(Mode::Normal);
    };
    let Some((op, _)) = operator else {
        draft.cursor = edit::rest(&draft.text, to);
        return Next::Mode(Mode::Normal);
    };
    let word = matches!(motion, Motion::WordForward | Motion::BigWordForward);
    let on_word = draft.text[cursor..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_whitespace());
    let span = if word && op == Operator::Change && on_word {
        // cw changes to the word's end, as ce.
        let end = if motion == Motion::WordForward {
            Motion::WordEnd
        } else {
            Motion::BigWordEnd
        };
        // On a word's last character, that character is the first word.
        let big = motion == Motion::BigWordForward;
        let (to, _) = if edit::at_word_end(&draft.text, cursor, big) {
            match total - 1 {
                0 => Some((cursor, edit::Reach::Inclusive)),
                more => edit::motion(&draft.text, cursor, end, more),
            }
        } else {
            edit::motion(&draft.text, cursor, end, total)
        }
        .unwrap_or((cursor, edit::Reach::Inclusive));
        edit::reach(&draft.text, cursor, to, edit::Reach::Inclusive)
    } else {
        let mut span = edit::reach(&draft.text, cursor, to, reach);
        if word && let Some(newline) = draft.text[span.start..span.end].find('\n') {
            // dw at a line's last word stops at the line's end.
            if newline > 0 {
                span.end = span.start + newline;
            }
        }
        span
    };
    Next::Mode(operate(draft, register, op, span))
}

/// Where `i`, `a`, `I`, `A`, `o` and `O` start inserting.
fn enter_insert(draft: &mut Draft, action: Action) {
    let cursor = draft.cursor;
    match action {
        Action::Append => {
            if cursor < edit::line_end(&draft.text, cursor) {
                draft.cursor = edit::next(&draft.text, cursor);
            }
        }
        Action::InsertStart => {
            if let Some((to, _)) = edit::motion(&draft.text, cursor, Motion::FirstNonBlank, 1) {
                draft.cursor = to;
            }
        }
        Action::AppendEnd => draft.cursor = edit::line_end(&draft.text, cursor),
        Action::OpenBelow => {
            draft.cursor = edit::line_end(&draft.text, cursor);
            draft.insert("\n");
        }
        Action::OpenAbove => {
            draft.cursor = edit::line_start(&draft.text, cursor);
            draft.insert("\n");
            draft.cursor -= 1;
        }
        _ => {}
    }
}

/// The text the one-key shorthands take: `x` as `dl`, `X` as `dh`, `D` as
/// `d$`, `C` as `c$`, `s` as `cl`, `S` as `cc` and `Y` as `yy`. `None`
/// when a delete would take nothing.
fn shorthand_span(text: &str, cursor: usize, action: Action, n: usize) -> Option<Span> {
    let span = match action {
        Action::DeleteChar | Action::Substitute => chars_after(text, cursor, n),
        Action::DeleteCharBack => {
            let start = edit::line_start(text, cursor);
            let mut from = cursor;
            for _ in 0..n {
                if from > start {
                    from = edit::prev(text, from);
                }
            }
            Span {
                start: from,
                end: cursor,
                lines: false,
            }
        }
        Action::DeleteToEnd | Action::ChangeToEnd => Span {
            start: cursor,
            end: lines_down(text, cursor, n).end,
            lines: false,
        },
        _ => return Some(lines_down(text, cursor, n)),
    };
    let deletes = matches!(
        action,
        Action::DeleteChar | Action::DeleteCharBack | Action::DeleteToEnd
    );
    (!deletes || span.start < span.end).then_some(span)
}

/// Where a motion takes the cursor: `j` and `k` keep the remembered
/// column across shorter lines.
fn step(draft: &Draft, motion: Motion, count: usize) -> Option<(usize, edit::Reach)> {
    let down = match motion {
        Motion::Down => true,
        Motion::Up => false,
        _ => return edit::motion(&draft.text, draft.cursor, motion, count),
    };
    match draft.column {
        Some(column) => edit::vertical_at(&draft.text, draft.cursor, down, count.max(1), column)
            .map(|to| (to, edit::Reach::Lines)),
        None => edit::motion(&draft.text, draft.cursor, motion, count),
    }
}
