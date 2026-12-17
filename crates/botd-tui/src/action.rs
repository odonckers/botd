//! The action table. Every user-visible action is one row: its name, what
//! it does, where it applies, its keys and its label in the options bar.
//! Key dispatch, the key help screen and the options bar all read it.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Where keys go. The first context of [`contexts`](crate::update) that
/// binds a key wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    /// Every context but text entry.
    Global,
    /// The transcript while it shows an open request.
    Request,
    Transcript,
    ComposerInsert,
    ComposerNormal,
    Side,
    Picker,
    Help,
}

impl Context {
    pub const fn title(self) -> &'static str {
        match self {
            Self::Global => "Anywhere",
            Self::Request => "A request waiting",
            Self::Transcript => "Conversation",
            Self::ComposerInsert => "Composer, insert",
            Self::ComposerNormal => "Composer, normal",
            Self::Side => "Task pane",
            Self::Picker => "Picker",
            Self::Help => "Keys",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenPicker,
    ToggleSide,
    Help,
    Quit,
    FocusNext,
    Interrupt,
    /// Picks option `n`, counted from 0, of the open request.
    Answer(usize),
    Down,
    Up,
    HalfDown,
    HalfUp,
    Top,
    Bottom,
    Compose,
    Send,
    Newline,
    NormalMode,
    Insert,
    Append,
    InsertStart,
    AppendEnd,
    Left,
    Right,
    WordForward,
    WordBack,
    LineStart,
    LineEnd,
    DeleteChar,
    Leave,
    Choose,
    Close,
}

/// A key: a code with the modifiers that must be held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key(pub KeyCode, pub KeyModifiers);

const fn ch(c: char) -> Key {
    Key(KeyCode::Char(c), KeyModifiers::NONE)
}

const fn ctrl(c: char) -> Key {
    Key(KeyCode::Char(c), KeyModifiers::CONTROL)
}

const fn code(code: KeyCode) -> Key {
    Key(code, KeyModifiers::NONE)
}

/// What triggers an action.
#[derive(Clone, Copy, Debug)]
pub enum Keys {
    /// Any of these keys.
    Any(&'static [Key]),
    /// This key twice, as vim's `gg`.
    Twice(char),
    /// A digit 1 to 9: [`Action::Answer`] of the digit less one.
    Digits,
}

pub struct Spec {
    pub action: Action,
    pub name: &'static str,
    pub description: &'static str,
    pub context: Context,
    pub keys: Keys,
    /// The label in the options bar, where the action is a tap target.
    pub bar: Option<&'static str>,
}

const fn spec(
    context: Context,
    action: Action,
    name: &'static str,
    keys: Keys,
    bar: Option<&'static str>,
    description: &'static str,
) -> Spec {
    Spec {
        action,
        name,
        description,
        context,
        keys,
        bar,
    }
}

use Action as A;
use Context as C;
use Keys::{Any, Digits, Twice};

#[rustfmt::skip]
pub const ACTIONS: &[Spec] = &[
    // The request context comes first so its keys win over the transcript's.
    spec(C::Request, A::Answer(0), "answer", Digits, None, "Answer the open request with that option."),
    spec(C::Transcript, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Scroll down a line."),
    spec(C::Transcript, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Scroll up a line."),
    spec(C::Transcript, A::HalfDown, "half_down", Any(&[ctrl('d'), code(KeyCode::PageDown)]), None, "Scroll down half a screen."),
    spec(C::Transcript, A::HalfUp, "half_up", Any(&[ctrl('u'), code(KeyCode::PageUp)]), None, "Scroll up half a screen."),
    spec(C::Transcript, A::Top, "top", Twice('g'), None, "Go to the start of the conversation."),
    spec(C::Transcript, A::Bottom, "bottom", Any(&[ch('G'), code(KeyCode::End)]), None, "Go to the end and follow it."),
    spec(C::Transcript, A::Compose, "compose", Any(&[ch('i'), ch('a'), code(KeyCode::Enter)]), Some("write"), "Write a message."),
    spec(C::ComposerInsert, A::Send, "send", Any(&[code(KeyCode::Enter)]), Some("send"), "Send the message, or answer the open question with it."),
    spec(C::ComposerInsert, A::Newline, "newline", Any(&[Key(KeyCode::Enter, KeyModifiers::ALT), Key(KeyCode::Enter, KeyModifiers::SHIFT), ctrl('j')]), None, "Start a new line."),
    spec(C::ComposerInsert, A::NormalMode, "normal_mode", Any(&[code(KeyCode::Esc)]), Some("normal"), "Leave insert mode."),
    spec(C::ComposerInsert, A::Interrupt, "interrupt", Any(&[ctrl('c')]), None, "Interrupt the running turn."),
    spec(C::ComposerInsert, A::FocusNext, "focus_next", Any(&[code(KeyCode::Tab)]), None, "Move focus to the next pane."),
    spec(C::ComposerNormal, A::Insert, "insert", Any(&[ch('i')]), Some("insert"), "Insert before the cursor."),
    spec(C::ComposerNormal, A::Append, "append", Any(&[ch('a')]), None, "Insert after the cursor."),
    spec(C::ComposerNormal, A::InsertStart, "insert_start", Any(&[ch('I')]), None, "Insert at the start."),
    spec(C::ComposerNormal, A::AppendEnd, "append_end", Any(&[ch('A')]), None, "Insert at the end."),
    spec(C::ComposerNormal, A::Left, "left", Any(&[ch('h'), code(KeyCode::Left)]), None, "Move left."),
    spec(C::ComposerNormal, A::Right, "right", Any(&[ch('l'), code(KeyCode::Right)]), None, "Move right."),
    spec(C::ComposerNormal, A::WordForward, "word_forward", Any(&[ch('w')]), None, "Move to the next word."),
    spec(C::ComposerNormal, A::WordBack, "word_back", Any(&[ch('b')]), None, "Move to the previous word."),
    spec(C::ComposerNormal, A::LineStart, "line_start", Any(&[ch('0'), code(KeyCode::Home)]), None, "Move to the start."),
    spec(C::ComposerNormal, A::LineEnd, "line_end", Any(&[ch('$'), code(KeyCode::End)]), None, "Move to the end."),
    spec(C::ComposerNormal, A::DeleteChar, "delete_char", Any(&[ch('x')]), None, "Delete the character under the cursor."),
    spec(C::ComposerNormal, A::Send, "send", Any(&[code(KeyCode::Enter)]), Some("send"), "Send the message."),
    spec(C::ComposerNormal, A::Leave, "leave", Any(&[code(KeyCode::Esc)]), Some("back"), "Go back to the conversation."),
    spec(C::Side, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Select the next row."),
    spec(C::Side, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Select the previous row."),
    spec(C::Side, A::Top, "top", Twice('g'), None, "Select the first row."),
    spec(C::Side, A::Bottom, "bottom", Any(&[ch('G')]), None, "Select the last row."),
    spec(C::Side, A::Choose, "open", Any(&[code(KeyCode::Enter)]), Some("open"), "Open the selected decision's session."),
    spec(C::Side, A::Leave, "leave", Any(&[code(KeyCode::Esc)]), Some("back"), "Go back to the conversation."),
    spec(C::Picker, A::Down, "down", Any(&[code(KeyCode::Down), ctrl('n'), ctrl('j')]), None, "Select the next row."),
    spec(C::Picker, A::Up, "up", Any(&[code(KeyCode::Up), ctrl('p'), ctrl('k')]), None, "Select the previous row."),
    spec(C::Picker, A::Choose, "choose", Any(&[code(KeyCode::Enter)]), Some("open"), "Open the selected row."),
    spec(C::Picker, A::Close, "close", Any(&[code(KeyCode::Esc)]), Some("close"), "Close the picker."),
    spec(C::Help, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Scroll down."),
    spec(C::Help, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Scroll up."),
    spec(C::Help, A::Close, "close", Any(&[code(KeyCode::Esc), ch('q'), ch('?')]), Some("close"), "Close the key help."),
    spec(C::Global, A::OpenPicker, "picker", Any(&[ch('p'), ch(' ')]), Some("sessions"), "Switch or start a session."),
    spec(C::Global, A::ToggleSide, "tasks", Any(&[ch('t')]), Some("tasks"), "Show or hide the task pane."),
    spec(C::Global, A::FocusNext, "focus_next", Any(&[code(KeyCode::Tab)]), None, "Move focus to the next pane."),
    spec(C::Global, A::Interrupt, "interrupt", Any(&[ctrl('c')]), Some("stop"), "Interrupt the running turn."),
    spec(C::Global, A::Help, "help", Any(&[ch('?')]), Some("keys"), "Show every key."),
    spec(C::Global, A::Quit, "quit", Any(&[ch('q')]), Some("quit"), "Quit bot. The daemon and its sessions keep running."),
];

/// The key text shown in help and the options bar.
pub fn key_label(keys: Keys) -> String {
    match keys {
        Keys::Any(keys) => keys.iter().map(|k| name(*k)).collect::<Vec<_>>().join(" "),
        Keys::Twice(c) => format!("{c}{c}"),
        Keys::Digits => "1-9".to_owned(),
    }
}

/// The first key alone, for the options bar.
pub fn first_key(keys: Keys) -> String {
    match keys {
        Keys::Any(keys) => keys.first().map(|k| name(*k)).unwrap_or_default(),
        other => key_label(other),
    }
}

fn name(Key(code, mods): Key) -> String {
    let base = match code {
        KeyCode::Char(' ') => "space".to_owned(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "enter".to_owned(),
        KeyCode::Esc => "esc".to_owned(),
        KeyCode::Tab => "tab".to_owned(),
        KeyCode::Up => "↑".to_owned(),
        KeyCode::Down => "↓".to_owned(),
        KeyCode::Left => "←".to_owned(),
        KeyCode::Right => "→".to_owned(),
        KeyCode::Home => "home".to_owned(),
        KeyCode::End => "end".to_owned(),
        KeyCode::PageUp => "pgup".to_owned(),
        KeyCode::PageDown => "pgdn".to_owned(),
        other => format!("{other:?}").to_lowercase(),
    };
    if mods.contains(KeyModifiers::CONTROL) {
        format!("^{base}")
    } else if mods.contains(KeyModifiers::ALT) {
        format!("alt-{base}")
    } else if mods.contains(KeyModifiers::SHIFT) {
        format!("shift-{base}")
    } else {
        base
    }
}

/// What a key does in `context`, given the pending prefix. `Pending` asks
/// for the next key.
#[derive(Debug, PartialEq, Eq)]
pub enum Match {
    Action(Action),
    Pending(char),
    None,
}

pub fn lookup(context: Context, key: KeyEvent, pending: Option<char>) -> Match {
    // Shift is part of an uppercase letter, not a modifier to match.
    let mods = match key.code {
        KeyCode::Char(_) => key.modifiers - KeyModifiers::SHIFT,
        _ => key.modifiers,
    };
    let mut prefix = false;
    for spec in ACTIONS.iter().filter(|s| s.context == context) {
        match spec.keys {
            Keys::Any(keys) => {
                if pending.is_none() && keys.iter().any(|k| k.0 == key.code && k.1 == mods) {
                    return Match::Action(spec.action);
                }
            }
            Keys::Twice(c) if key.code == KeyCode::Char(c) && mods.is_empty() => {
                if pending == Some(c) {
                    return Match::Action(spec.action);
                }
                prefix = true;
            }
            Keys::Twice(_) => {}
            Keys::Digits => {
                if let (KeyCode::Char(d @ '1'..='9'), true, None) =
                    (key.code, mods.is_empty(), pending)
                {
                    return Match::Action(Action::Answer(d as usize - '1' as usize));
                }
            }
        }
    }
    match key.code {
        KeyCode::Char(c) if prefix && pending.is_none() => Match::Pending(c),
        _ => Match::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn a_context_binds_each_key_once() {
        let contexts = [
            C::Global,
            C::Request,
            C::Transcript,
            C::ComposerInsert,
            C::ComposerNormal,
            C::Side,
            C::Picker,
            C::Help,
        ];
        for context in contexts {
            let mut seen: Vec<Key> = Vec::new();
            for spec in ACTIONS.iter().filter(|s| s.context == context) {
                if let Keys::Any(keys) = spec.keys {
                    for k in keys {
                        assert!(!seen.contains(k), "{k:?} twice in {context:?}");
                        seen.push(*k);
                    }
                }
            }
        }
    }

    #[test]
    fn gg_waits_for_the_second_g() {
        assert_eq!(lookup(C::Transcript, key('g'), None), Match::Pending('g'));
        assert_eq!(
            lookup(C::Transcript, key('g'), Some('g')),
            Match::Action(A::Top)
        );
        assert_eq!(lookup(C::Transcript, key('j'), Some('g')), Match::None);
    }

    #[test]
    fn an_uppercase_letter_matches_with_shift_held() {
        let shifted = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(
            lookup(C::Transcript, shifted, None),
            Match::Action(A::Bottom)
        );
    }
}
