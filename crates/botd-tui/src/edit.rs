//! Vim editing on a draft's text: motions, text objects and the changes
//! operators make. Positions are byte offsets on char boundaries. Nothing
//! here knows about keys or modes; the update function maps keys to these.

use crate::action::Motion;
use crate::model::{Draft, Register};

/// How a motion's target bounds the text an operator takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Up to the target, not including it: `w`, `b`, `h`.
    Exclusive,
    /// Through the target: `e`, `$`, `f`.
    Inclusive,
    /// Every line from the cursor's to the target's: `j`, `gg`.
    Lines,
}

/// A stretch of text: bytes `start..end`, or the whole lines they touch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub lines: bool,
}

fn at(text: &str, i: usize) -> Option<char> {
    text.get(i..)?.chars().next()
}

pub fn next(text: &str, i: usize) -> usize {
    at(text, i).map_or(text.len(), |c| i + c.len_utf8())
}

pub fn prev(text: &str, i: usize) -> usize {
    text[..i].char_indices().next_back().map_or(0, |(p, _)| p)
}

pub fn line_start(text: &str, i: usize) -> usize {
    text[..i].rfind('\n').map_or(0, |p| p + 1)
}

/// The end of the line: the offset of its newline, or the text's end.
pub fn line_end(text: &str, i: usize) -> usize {
    text[i..].find('\n').map_or(text.len(), |p| i + p)
}

fn first_non_blank(text: &str, i: usize) -> usize {
    let start = line_start(text, i);
    let end = line_end(text, start);
    text[start..end]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map_or(end, |(p, _)| start + p)
}

/// Where normal mode may rest: on a character, never past the end or on
/// a line's newline unless the line is empty.
pub fn rest(text: &str, i: usize) -> usize {
    let i = i.min(text.len());
    let start = line_start(text, i);
    if (i == text.len() || at(text, i) == Some('\n')) && i > start {
        prev(text, i)
    } else {
        i
    }
}

/// 0 for space, 1 for a word character, 2 for other marks. A big word
/// counts every mark as a word character.
fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

fn word_forward(text: &str, from: usize, big: bool) -> usize {
    let mut i = from;
    if let Some(c) = at(text, i) {
        let kind = class(c, big);
        if kind != 0 {
            while at(text, i).is_some_and(|c| class(c, big) == kind) {
                i = next(text, i);
            }
        }
    }
    while let Some(c) = at(text, i).filter(|c| c.is_whitespace()) {
        let after = next(text, i);
        // An empty line counts as a word.
        if c == '\n' && at(text, after) == Some('\n') {
            return after;
        }
        i = after;
    }
    i
}

fn word_end(text: &str, from: usize, big: bool) -> usize {
    let mut i = next(text, from);
    while at(text, i).is_some_and(char::is_whitespace) {
        i = next(text, i);
    }
    let Some(c) = at(text, i) else {
        return prev(text, text.len());
    };
    let kind = class(c, big);
    while at(text, next(text, i)).is_some_and(|c| class(c, big) == kind) {
        i = next(text, i);
    }
    i
}

fn word_back(text: &str, from: usize, big: bool) -> usize {
    if from == 0 {
        return 0;
    }
    let mut i = prev(text, from);
    while i > 0 && at(text, i).is_some_and(char::is_whitespace) {
        i = prev(text, i);
    }
    let Some(c) = at(text, i) else { return 0 };
    let kind = class(c, big);
    while i > 0 && at(text, prev(text, i)).is_some_and(|c| class(c, big) == kind) {
        i = prev(text, i);
    }
    i
}

/// The column of `i`, in characters from its line's start.
pub fn column(text: &str, i: usize) -> usize {
    text[line_start(text, i)..i].chars().count()
}

/// Whether `i` is on the last character of a word.
pub fn at_word_end(text: &str, i: usize, big: bool) -> bool {
    match at(text, i) {
        Some(c) if !c.is_whitespace() => {
            at(text, next(text, i)).is_none_or(|n| class(n, big) != class(c, big))
        }
        _ => false,
    }
}

/// The line `count` lines below or above, at the same column, or `None`
/// past the first or last line.
fn vertical(text: &str, from: usize, down: bool, count: usize) -> Option<usize> {
    vertical_at(text, from, down, count, column(text, from))
}

/// As [`vertical`], at `column`, or the line's end where it is shorter.
pub fn vertical_at(
    text: &str,
    from: usize,
    down: bool,
    count: usize,
    column: usize,
) -> Option<usize> {
    let start = line_start(text, from);
    let mut line = start;
    for _ in 0..count {
        line = if down {
            let end = line_end(text, line);
            (end < text.len()).then_some(end + 1)?
        } else {
            (line > 0).then(|| line_start(text, line - 1))?
        };
    }
    let end = line_end(text, line);
    Some(
        text[line..end]
            .char_indices()
            .nth(column)
            .map_or(end, |(p, _)| line + p),
    )
}

/// The `count`th line, counted from 1, or the last.
fn nth_line(text: &str, count: usize) -> usize {
    let mut line = 0;
    for _ in 1..count {
        let end = line_end(text, line);
        if end >= text.len() {
            break;
        }
        line = end + 1;
    }
    line
}

fn find(text: &str, from: usize, target: char, forward: bool, count: usize) -> Option<usize> {
    let start = line_start(text, from);
    let end = line_end(text, from);
    let mut found = None;
    let mut seen = 0;
    if forward {
        for (p, c) in text[next(text, from).min(end)..end].char_indices() {
            if c == target {
                seen += 1;
                if seen == count {
                    found = Some(next(text, from).min(end) + p);
                    break;
                }
            }
        }
    } else {
        for (p, c) in text[start..from].char_indices().rev() {
            if c == target {
                seen += 1;
                if seen == count {
                    found = Some(start + p);
                    break;
                }
            }
        }
    }
    found
}

/// Where `motion` repeated `count` times takes the cursor, and how far an
/// operator reaches with it. `None` when the motion cannot move, as `j`
/// on the last line.
pub fn motion(text: &str, from: usize, motion: Motion, count: usize) -> Option<(usize, Reach)> {
    let count = count.max(1);
    let repeat = |f: &dyn Fn(usize) -> usize| (0..count).fold(from, |i, _| f(i));
    let (to, reach) = match motion {
        Motion::Left => {
            let start = line_start(text, from);
            let mut i = from;
            for _ in 0..count {
                if i > start {
                    i = prev(text, i);
                }
            }
            (i, Reach::Exclusive)
        }
        Motion::Right => {
            let end = line_end(text, from);
            let mut i = from;
            for _ in 0..count {
                if i < end {
                    i = next(text, i);
                }
            }
            (i, Reach::Exclusive)
        }
        Motion::Down => (vertical(text, from, true, count)?, Reach::Lines),
        Motion::Up => (vertical(text, from, false, count)?, Reach::Lines),
        Motion::WordForward => (repeat(&|i| word_forward(text, i, false)), Reach::Exclusive),
        Motion::BigWordForward => (repeat(&|i| word_forward(text, i, true)), Reach::Exclusive),
        Motion::WordBack => (repeat(&|i| word_back(text, i, false)), Reach::Exclusive),
        Motion::BigWordBack => (repeat(&|i| word_back(text, i, true)), Reach::Exclusive),
        Motion::WordEnd => (repeat(&|i| word_end(text, i, false)), Reach::Inclusive),
        Motion::BigWordEnd => (repeat(&|i| word_end(text, i, true)), Reach::Inclusive),
        Motion::LineStart => (line_start(text, from), Reach::Exclusive),
        Motion::FirstNonBlank => (first_non_blank(text, from), Reach::Exclusive),
        Motion::LineEnd => {
            let line = if count > 1 {
                vertical(text, from, true, count - 1)?
            } else {
                from
            };
            let end = line_end(text, line);
            if end == line_start(text, line) {
                // An empty line has nothing to reach through.
                (end, Reach::Exclusive)
            } else {
                (prev(text, end), Reach::Inclusive)
            }
        }
        Motion::Top => (first_non_blank(text, nth_line(text, count)), Reach::Lines),
        Motion::Bottom => {
            let line = if count > 1 {
                nth_line(text, count)
            } else {
                line_start(text, text.len())
            };
            (first_non_blank(text, line), Reach::Lines)
        }
        Motion::FindForward(c) => (find(text, from, c, true, count)?, Reach::Inclusive),
        Motion::FindBack(c) => (find(text, from, c, false, count)?, Reach::Exclusive),
        Motion::TillForward(c) => {
            let found = find(text, from, c, true, count)?;
            (prev(text, found), Reach::Inclusive)
        }
        Motion::TillBack(c) => {
            let found = find(text, from, c, false, count)?;
            (next(text, found), Reach::Exclusive)
        }
    };
    Some((to, reach))
}

/// The text an operator takes from the cursor to a motion's target.
pub fn reach(text: &str, from: usize, to: usize, reach: Reach) -> Span {
    let (low, high) = (from.min(to), from.max(to));
    match reach {
        Reach::Exclusive => Span {
            start: low,
            end: high,
            lines: false,
        },
        Reach::Inclusive => Span {
            start: low,
            end: next(text, high).min(text.len()),
            lines: false,
        },
        Reach::Lines => lines(text, low, high),
    }
}

/// Whole lines from the one holding `low` to the one holding `high`.
pub fn lines(text: &str, low: usize, high: usize) -> Span {
    Span {
        start: line_start(text, low),
        end: line_end(text, high),
        lines: true,
    }
}

/// A text object around the cursor: `kind` is the key after `i` or `a`.
pub fn object(text: &str, from: usize, around: bool, kind: char) -> Option<Span> {
    match kind {
        'w' | 'W' => Some(word_object(text, from, around, kind == 'W')),
        'p' => Some(paragraph(text, from, around)),
        '"' | '\'' | '`' => quoted(text, from, around, kind),
        '(' | ')' | 'b' => bracketed(text, from, around, '(', ')'),
        '[' | ']' => bracketed(text, from, around, '[', ']'),
        '{' | '}' | 'B' => bracketed(text, from, around, '{', '}'),
        '<' | '>' => bracketed(text, from, around, '<', '>'),
        _ => None,
    }
}

fn word_object(text: &str, from: usize, around: bool, big: bool) -> Span {
    let line = (line_start(text, from), line_end(text, from));
    let kind = at(text, from).filter(|c| *c != '\n').map(|c| class(c, big));
    let same = |i: usize| at(text, i).filter(|c| *c != '\n').map(|c| class(c, big)) == kind;
    let mut start = from;
    while start > line.0 && same(prev(text, start)) {
        start = prev(text, start);
    }
    let mut end = from;
    while end < line.1 && same(end) {
        end = next(text, end);
    }
    if around && kind != Some(0) {
        let space = |i: usize| at(text, i).is_some_and(|c| c.is_whitespace() && c != '\n');
        let mut after = end;
        while after < line.1 && space(after) {
            after = next(text, after);
        }
        if after > end {
            end = after;
        } else {
            while start > line.0 && space(prev(text, start)) {
                start = prev(text, start);
            }
        }
    }
    Span {
        start,
        end,
        lines: false,
    }
}

fn blank_line(text: &str, line: usize) -> bool {
    text[line..line_end(text, line)].trim().is_empty()
}

fn paragraph(text: &str, from: usize, around: bool) -> Span {
    let blank = blank_line(text, line_start(text, from));
    let mut first = line_start(text, from);
    while first > 0 {
        let above = line_start(text, first - 1);
        if blank_line(text, above) != blank {
            break;
        }
        first = above;
    }
    let mut last = first;
    loop {
        let end = line_end(text, last);
        if end >= text.len() || blank_line(text, end + 1) != blank {
            break;
        }
        last = end + 1;
    }
    if around {
        loop {
            let end = line_end(text, last);
            if end >= text.len() || !blank_line(text, end + 1) {
                break;
            }
            last = end + 1;
        }
    }
    lines(text, first, last)
}

fn quoted(text: &str, from: usize, around: bool, quote: char) -> Option<Span> {
    let start = line_start(text, from);
    let end = line_end(text, from);
    let marks: Vec<usize> = text[start..end]
        .char_indices()
        .filter(|(_, c)| *c == quote)
        .map(|(p, _)| start + p)
        .collect();
    let (open, close) = marks
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[open, close]| (*open, *close))
        .find(|(_, close)| from <= *close)?;
    Some(if around {
        Span {
            start: open,
            end: next(text, close),
            lines: false,
        }
    } else {
        Span {
            start: next(text, open),
            end: close,
            lines: false,
        }
    })
}

fn bracketed(text: &str, from: usize, around: bool, open: char, close: char) -> Option<Span> {
    let mut depth = 0usize;
    let mut left = None;
    let mut i = from;
    if at(text, i) == Some(close) {
        depth += 1;
    }
    loop {
        match at(text, i) {
            Some(c) if c == open && depth == 0 => {
                left = Some(i);
                break;
            }
            Some(c) if c == open => depth -= 1,
            Some(c) if c == close && i != from => depth += 1,
            _ => {}
        }
        if i == 0 {
            break;
        }
        i = prev(text, i);
    }
    let left = left?;
    let mut depth = 0usize;
    let mut right = None;
    let mut j = next(text, left);
    while let Some(c) = at(text, j) {
        if c == open {
            depth += 1;
        } else if c == close {
            if depth == 0 {
                right = Some(j);
                break;
            }
            depth -= 1;
        }
        j = next(text, j);
    }
    let right = right?;
    Some(if around {
        Span {
            start: left,
            end: next(text, right),
            lines: false,
        }
    } else {
        Span {
            start: next(text, left),
            end: right,
            lines: false,
        }
    })
}

impl Draft {
    /// Saves the text for undo before a change.
    pub fn snapshot(&mut self) {
        self.undo.push((self.text.clone(), self.cursor));
        self.redo.clear();
    }

    pub fn undo(&mut self) {
        if let Some((text, cursor)) = self.undo.pop() {
            let now = (std::mem::replace(&mut self.text, text), self.cursor);
            self.redo.push(now);
            self.cursor = rest(&self.text, cursor);
        }
    }

    pub fn redo(&mut self) {
        if let Some((text, cursor)) = self.redo.pop() {
            let now = (std::mem::replace(&mut self.text, text), self.cursor);
            self.undo.push(now);
            self.cursor = rest(&self.text, cursor);
        }
    }

    pub fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let p = prev(&self.text, self.cursor);
            self.text.replace_range(p..self.cursor, "");
            self.cursor = p;
        }
    }

    pub fn delete(&mut self) {
        let n = next(&self.text, self.cursor);
        self.text.replace_range(self.cursor..n, "");
    }

    /// Takes a span out of the text, returning what it held. Whole lines
    /// take their newline with them.
    pub fn cut(&mut self, span: Span) -> Register {
        let taken = self.text[span.start..span.end].to_owned();
        let (start, end) = if span.lines {
            if span.end < self.text.len() {
                (span.start, span.end + 1)
            } else if span.start > 0 {
                (span.start - 1, span.end)
            } else {
                (span.start, span.end)
            }
        } else {
            (span.start, span.end)
        };
        self.text.replace_range(start..end, "");
        self.cursor = if span.lines {
            first_non_blank(&self.text, start.min(self.text.len()))
        } else {
            start
        };
        Register {
            text: taken,
            lines: span.lines,
        }
    }

    /// Puts `register` after the cursor, or before it, `count` times.
    pub fn put(&mut self, register: &Register, after: bool, count: usize) {
        if register.lines {
            let lines = vec![register.text.as_str(); count.max(1)].join("\n");
            if after {
                let end = line_end(&self.text, self.cursor);
                self.text.insert_str(end, &format!("\n{lines}"));
                self.cursor = end + 1;
            } else {
                let start = line_start(&self.text, self.cursor);
                self.text.insert_str(start, &format!("{lines}\n"));
                self.cursor = start;
            }
            self.cursor = first_non_blank(&self.text, self.cursor);
        } else if !register.text.is_empty() {
            let body = register.text.repeat(count.max(1));
            let at = if after && line_end(&self.text, self.cursor) > self.cursor {
                next(&self.text, self.cursor)
            } else {
                self.cursor
            };
            self.text.insert_str(at, &body);
            self.cursor = prev(&self.text, at + body.len());
        }
    }

    /// Joins `count` lines, at least two, with single spaces.
    pub fn join(&mut self, count: usize) {
        for _ in 0..count.saturating_sub(1).max(1) {
            let end = line_end(&self.text, self.cursor);
            if end >= self.text.len() {
                return;
            }
            let rest = &self.text[end + 1..];
            let skipped = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            let next_line = &rest[skipped..];
            let trailing = self.text[..end].ends_with([' ', '\t']);
            let space = if trailing || next_line.is_empty() || next_line.starts_with(['\n', ')']) {
                ""
            } else {
                " "
            };
            self.text.replace_range(end..end + 1 + skipped, space);
            self.cursor = end;
        }
    }

    /// Switches the case of each character in `start..end`, returning
    /// where the changed text now ends: some letters change length.
    pub fn toggle_case(&mut self, start: usize, end: usize) -> usize {
        let flipped: String = self.text[start..end]
            .chars()
            .flat_map(|c| -> Box<dyn Iterator<Item = char>> {
                if c.is_lowercase() {
                    Box::new(c.to_uppercase())
                } else {
                    Box::new(c.to_lowercase())
                }
            })
            .collect();
        self.text.replace_range(start..end, &flipped);
        start + flipped.len()
    }

    /// Replaces `count` characters from the cursor with `with`, if the
    /// line has that many.
    pub fn replace(&mut self, with: char, count: usize) -> bool {
        let end = line_end(&self.text, self.cursor);
        let mut stop = self.cursor;
        for _ in 0..count.max(1) {
            if stop >= end {
                return false;
            }
            stop = next(&self.text, stop);
        }
        let new = with.to_string().repeat(count.max(1));
        self.text.replace_range(self.cursor..stop, &new);
        self.cursor = prev(&self.text, self.cursor + new.len());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w_stops_at_marks_and_empty_lines() {
        let text = "foo.bar baz\n\nqux";
        let to = |from| word_forward(text, from, false);
        assert_eq!(to(0), 3);
        assert_eq!(to(3), 4);
        assert_eq!(to(4), 8);
        assert_eq!(to(8), 12);
        assert_eq!(to(12), 13);
        assert_eq!(word_forward(text, 0, true), 8);
    }

    #[test]
    fn j_keeps_the_column_and_stops_at_short_lines() {
        let text = "hello\nhi\nworld";
        assert_eq!(vertical(text, 4, true, 1), Some(8));
        assert_eq!(vertical(text, 4, true, 2), Some(13));
        assert_eq!(vertical(text, 4, true, 3), None);
        assert_eq!(vertical(text, 13, false, 2), Some(4));
    }

    #[test]
    fn objects_find_their_delimiters() {
        let text = "call(a, (b), c) \"q\"";
        let inner = object(text, 5, false, '(').unwrap();
        assert_eq!(&text[inner.start..inner.end], "a, (b), c");
        let around = object(text, 9, true, 'b').unwrap();
        assert_eq!(&text[around.start..around.end], "(b)");
        let quote = object(text, 0, false, '"').unwrap();
        assert_eq!(&text[quote.start..quote.end], "q");
        let word = object(text, 1, true, 'w').unwrap();
        assert_eq!(&text[word.start..word.end], "call");
    }

    #[test]
    fn whole_lines_cut_and_put_back() {
        let mut draft = Draft {
            text: "one\ntwo\nthree".to_owned(),
            cursor: 5,
            ..Draft::default()
        };
        let span = lines(&draft.text, 5, 5);
        let register = draft.cut(span);
        assert_eq!(draft.text, "one\nthree");
        assert_eq!(register.text, "two");
        draft.put(&register, true, 1);
        assert_eq!(draft.text, "one\nthree\ntwo");
        draft.cursor = 0;
        draft.put(&register, false, 1);
        assert_eq!(draft.text, "two\none\nthree\ntwo");
    }
}
