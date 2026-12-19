//! The action table. Every user-visible action is one row: its name, what
//! it does, where it applies, its keys and its label in the options bar.
//! Key dispatch, the key help screen and the options bar all read it.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::tools::ToolKind;

/// Where keys go. Each is one layer of keys; the update function stacks
/// the layers that apply for focus and mode, and the first that binds a
/// key wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    /// Every pane outside text entry.
    Global,
    /// Everywhere, even while typing.
    Always,
    /// The next key after the pane prefix, ^x.
    Panes,
    /// The transcript while it shows an open request.
    Request,
    Transcript,
    ComposerInsert,
    ComposerNormal,
    ComposerVisual,
    /// After an operator, such as `d`, waiting for what it acts on.
    Operator,
    /// Motions, shared by normal mode, visual mode and operators.
    Motion,
    Side,
    /// The menu a task opens: details, chat, threads.
    Task,
    /// A task's or a thread's details.
    Details,
    Picker,
    Help,
}

impl Context {
    /// Every context, in the order the key help lists them.
    pub const ALL: [Self; 15] = [
        Self::Global,
        Self::Always,
        Self::Panes,
        Self::Transcript,
        Self::Request,
        Self::ComposerInsert,
        Self::ComposerNormal,
        Self::Motion,
        Self::Operator,
        Self::ComposerVisual,
        Self::Side,
        Self::Task,
        Self::Details,
        Self::Picker,
        Self::Help,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Global => "Any pane",
            Self::Always => "Anywhere, even while typing",
            Self::Panes => "After ^x, the pane prefix",
            Self::Request => "A request waiting",
            Self::Transcript => "Conversation",
            Self::ComposerInsert => "Composer, insert mode",
            Self::ComposerNormal => "Composer, normal mode",
            Self::ComposerVisual => "Composer, visual mode",
            Self::Operator => "Composer, after d, c or y",
            Self::Motion => "Composer motions, in normal and visual mode and after an operator",
            Self::Side => "Task pane",
            Self::Task => "Task menu",
            Self::Details => "Details",
            Self::Picker => "Picker",
            Self::Help => "Keys",
        }
    }

    /// The name of the context under `[keys]`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Always => "always",
            Self::Panes => "panes",
            Self::Request => "request",
            Self::Transcript => "transcript",
            Self::ComposerInsert => "composer_insert",
            Self::ComposerNormal => "composer_normal",
            Self::ComposerVisual => "composer_visual",
            Self::Operator => "operator",
            Self::Motion => "motion",
            Self::Side => "side",
            Self::Task => "task",
            Self::Details => "details",
            Self::Picker => "picker",
            Self::Help => "help",
        }
    }
}

/// Where the cursor goes in the composer. The `char` of a find is the
/// key typed after `f`, `t`, `F` or `T`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Down,
    Up,
    WordForward,
    WordBack,
    WordEnd,
    BigWordForward,
    BigWordBack,
    BigWordEnd,
    LineStart,
    FirstNonBlank,
    LineEnd,
    Top,
    Bottom,
    FindForward(char),
    FindBack(char),
    TillForward(char),
    TillBack(char),
}

/// What `d`, `c` and `y` do to the text a motion or object covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Delete,
    Change,
    Yank,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Opens the selected bot or session in a new Rex tab.
    NewTab,
    /// Opens the `[tools]` command of a kind for the thread on screen.
    Tool(ToolKind),
    OpenPicker,
    /// Opens the command palette.
    Palette,
    ToggleSide,
    Help,
    Quit,
    FocusNext,
    /// The pane prefix: the next key moves between panes.
    Panes,
    FocusLeft,
    FocusDown,
    FocusUp,
    FocusRight,
    /// Drops a pending prefix, operator, count or selection.
    Cancel,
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
    DeleteWordBack,
    DeleteLineBack,
    NormalMode,
    Insert,
    Append,
    InsertStart,
    AppendEnd,
    OpenBelow,
    OpenAbove,
    Move(Motion),
    Operator(Operator),
    /// `dd`, `cc` and `yy`: the operator on whole lines.
    Lines(Operator),
    /// A text object: `iw`, `a(` and the like. `around` takes the
    /// delimiters or the trailing space too.
    Object {
        around: bool,
        kind: char,
    },
    DeleteChar,
    DeleteCharBack,
    DeleteToEnd,
    ChangeToEnd,
    Substitute,
    SubstituteLine,
    YankLine,
    Replace(char),
    Join,
    ToggleCase,
    PasteAfter,
    PasteBefore,
    Undo,
    Redo,
    Visual,
    VisualLine,
    /// In visual mode, moves the cursor to the other end.
    SwapEnds,
    Leave,
    Choose,
    Close,
    /// Shows a task's thread tree.
    Unfold,
    /// Folds a task's thread tree away.
    Fold,
    /// Opens the details of a task or of the thread selected.
    Details,
    /// Opens a task's chat.
    Chat,
}

impl Action {
    /// The action with the key typed after its prefix: the character to
    /// find, replace with, or the kind of text object.
    const fn with_char(self, c: char) -> Self {
        match self {
            Self::Move(Motion::FindForward(_)) => Self::Move(Motion::FindForward(c)),
            Self::Move(Motion::FindBack(_)) => Self::Move(Motion::FindBack(c)),
            Self::Move(Motion::TillForward(_)) => Self::Move(Motion::TillForward(c)),
            Self::Move(Motion::TillBack(_)) => Self::Move(Motion::TillBack(c)),
            Self::Replace(_) => Self::Replace(c),
            Self::Object { around, .. } => Self::Object { around, kind: c },
            other => other,
        }
    }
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
    /// This key, then any character, which the action takes: `f` then the
    /// character to find.
    Then(char, &'static str),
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
use Keys::{Any, Digits, Then, Twice};
use Motion as M;
use Operator as O;

const ENTER: KeyCode = KeyCode::Enter;
const ESC: KeyCode = KeyCode::Esc;

#[rustfmt::skip]
pub const ACTIONS: &[Spec] = &[
    spec(C::Always, A::Panes, "panes", Any(&[ctrl('x')]), Some("panes"), "Pane prefix: the next key moves between panes."),
    spec(C::Always, A::Interrupt, "interrupt", Any(&[ctrl('c')]), Some("stop"), "Interrupt the running turn."),

    spec(C::Panes, A::FocusLeft, "focus_left", Any(&[ch('h'), code(KeyCode::Left), ctrl('h')]), Some("left"), "Focus the pane on the left."),
    spec(C::Panes, A::FocusDown, "focus_down", Any(&[ch('j'), code(KeyCode::Down), ctrl('j')]), Some("down"), "Focus the pane below."),
    spec(C::Panes, A::FocusUp, "focus_up", Any(&[ch('k'), code(KeyCode::Up), ctrl('k')]), Some("up"), "Focus the pane above."),
    spec(C::Panes, A::FocusRight, "focus_right", Any(&[ch('l'), code(KeyCode::Right), ctrl('l')]), Some("right"), "Focus the task pane, opening it if hidden."),
    spec(C::Panes, A::FocusNext, "focus_next", Any(&[ch('w'), code(KeyCode::Tab), ctrl('w'), ctrl('x')]), None, "Focus the next pane."),
    spec(C::Panes, A::OpenPicker, "picker", Any(&[ch('p'), ch(' ')]), Some("sessions"), "Switch to a session or bot, or start a session."),
    spec(C::Panes, A::Palette, "palette", Any(&[ch('P'), ch(':')]), Some("commands"), "Find and run any command."),
    spec(C::Panes, A::ToggleSide, "tasks", Any(&[ch('t')]), Some("tasks"), "Show or hide the task pane."),
    spec(C::Panes, A::Tool(ToolKind::Diff), "diff", Any(&[ch('d')]), Some("diff"), "Open `tools.diff` on the thread's folder."),
    spec(C::Panes, A::Tool(ToolKind::Git), "git", Any(&[ch('g')]), Some("git"), "Open `tools.git` on the thread's repository."),
    spec(C::Panes, A::Tool(ToolKind::Markdown), "markdown", Any(&[ch('m')]), Some("markdown"), "Open `tools.markdown` on the thread's folder."),
    spec(C::Panes, A::Tool(ToolKind::Files), "files", Any(&[ch('f')]), Some("files"), "Open `tools.files` on the thread's folder."),
    spec(C::Panes, A::Tool(ToolKind::Browser), "browser", Any(&[ch('b')]), Some("browser"), "Open `tools.browser` on a link from the thread."),
    spec(C::Panes, A::Help, "help", Any(&[ch('?')]), Some("keys"), "Show every key."),
    spec(C::Panes, A::Quit, "quit", Any(&[ch('q')]), Some("quit"), "Quit bot. The daemon and its sessions keep running."),
    spec(C::Panes, A::Cancel, "cancel", Any(&[code(ESC)]), Some("cancel"), "Leave the prefix. Any key it does not bind leaves it too."),

    // The request context comes first so its keys win over the transcript's.
    spec(C::Request, A::Answer(0), "answer", Digits, None, "Answer the open request with that option."),
    spec(C::Transcript, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Scroll down a line."),
    spec(C::Transcript, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Scroll up a line."),
    spec(C::Transcript, A::HalfDown, "half_down", Any(&[ctrl('d'), code(KeyCode::PageDown)]), None, "Scroll down half a screen."),
    spec(C::Transcript, A::HalfUp, "half_up", Any(&[ctrl('u'), code(KeyCode::PageUp)]), None, "Scroll up half a screen."),
    spec(C::Transcript, A::Top, "top", Twice('g'), None, "Go to the start of the conversation."),
    spec(C::Transcript, A::Bottom, "bottom", Any(&[ch('G'), code(KeyCode::End)]), None, "Go to the end and follow it."),
    spec(C::Transcript, A::Compose, "compose", Any(&[ch('i'), ch('a'), code(ENTER)]), Some("write"), "Write a message."),

    spec(C::ComposerInsert, A::Send, "send", Any(&[code(ENTER)]), Some("send"), "Send the message, or answer the open question with it."),
    spec(C::ComposerInsert, A::Newline, "newline", Any(&[Key(ENTER, KeyModifiers::SHIFT), Key(ENTER, KeyModifiers::ALT), ctrl('j')]), Some("newline"), "Start a new line. Shift-enter needs a terminal that reports it; alt-enter and ^j work in every terminal."),
    spec(C::ComposerInsert, A::NormalMode, "normal_mode", Any(&[code(ESC)]), Some("normal"), "Leave insert mode."),
    spec(C::ComposerInsert, A::DeleteWordBack, "delete_word_back", Any(&[ctrl('w')]), None, "Delete the word before the cursor."),
    spec(C::ComposerInsert, A::DeleteLineBack, "delete_line_back", Any(&[ctrl('u')]), None, "Delete from the start of the line to the cursor."),
    spec(C::ComposerInsert, A::FocusNext, "focus_next", Any(&[code(KeyCode::Tab)]), None, "Move focus to the next pane."),

    spec(C::ComposerNormal, A::Insert, "insert", Any(&[ch('i')]), Some("insert"), "Insert before the cursor."),
    spec(C::ComposerNormal, A::Append, "append", Any(&[ch('a')]), None, "Insert after the cursor."),
    spec(C::ComposerNormal, A::InsertStart, "insert_start", Any(&[ch('I')]), None, "Insert before the first character of the line that is not a space."),
    spec(C::ComposerNormal, A::AppendEnd, "append_end", Any(&[ch('A')]), None, "Insert at the end of the line."),
    spec(C::ComposerNormal, A::OpenBelow, "open_below", Any(&[ch('o')]), None, "Start a new line below and insert there."),
    spec(C::ComposerNormal, A::OpenAbove, "open_above", Any(&[ch('O')]), None, "Start a new line above and insert there."),
    spec(C::ComposerNormal, A::Operator(O::Delete), "delete", Any(&[ch('d')]), None, "Delete what the next motion or text object covers."),
    spec(C::ComposerNormal, A::Operator(O::Change), "change", Any(&[ch('c')]), None, "Delete what the next motion or text object covers, then insert."),
    spec(C::ComposerNormal, A::Operator(O::Yank), "yank", Any(&[ch('y')]), None, "Copy what the next motion or text object covers."),
    spec(C::ComposerNormal, A::DeleteChar, "delete_char", Any(&[ch('x'), code(KeyCode::Delete)]), None, "Delete the character under the cursor."),
    spec(C::ComposerNormal, A::DeleteCharBack, "delete_char_back", Any(&[ch('X')]), None, "Delete the character before the cursor."),
    spec(C::ComposerNormal, A::DeleteToEnd, "delete_to_end", Any(&[ch('D')]), None, "Delete to the end of the line."),
    spec(C::ComposerNormal, A::ChangeToEnd, "change_to_end", Any(&[ch('C')]), None, "Change to the end of the line."),
    spec(C::ComposerNormal, A::Substitute, "substitute", Any(&[ch('s')]), None, "Delete the character under the cursor and insert."),
    spec(C::ComposerNormal, A::SubstituteLine, "substitute_line", Any(&[ch('S')]), None, "Change the whole line."),
    spec(C::ComposerNormal, A::YankLine, "yank_line", Any(&[ch('Y')]), None, "Copy the whole line."),
    spec(C::ComposerNormal, A::Replace(' '), "replace", Then('r', "r{char}"), None, "Replace the character under the cursor with the next one typed."),
    spec(C::ComposerNormal, A::Join, "join", Any(&[ch('J')]), None, "Join the next line to this one."),
    spec(C::ComposerNormal, A::ToggleCase, "toggle_case", Any(&[ch('~')]), None, "Switch the case of the character under the cursor and move right."),
    spec(C::ComposerNormal, A::PasteAfter, "paste_after", Any(&[ch('p')]), None, "Paste after the cursor, or below the line for whole lines."),
    spec(C::ComposerNormal, A::PasteBefore, "paste_before", Any(&[ch('P')]), None, "Paste before the cursor, or above the line for whole lines."),
    spec(C::ComposerNormal, A::Undo, "undo", Any(&[ch('u')]), None, "Undo the last change."),
    spec(C::ComposerNormal, A::Redo, "redo", Any(&[ctrl('r')]), None, "Redo what undo took back."),
    spec(C::ComposerNormal, A::Visual, "visual", Any(&[ch('v')]), Some("visual"), "Select characters."),
    spec(C::ComposerNormal, A::VisualLine, "visual_line", Any(&[ch('V')]), None, "Select whole lines."),
    spec(C::ComposerNormal, A::Send, "send", Any(&[code(ENTER)]), Some("send"), "Send the message."),
    spec(C::ComposerNormal, A::Cancel, "cancel", Any(&[code(ESC)]), None, "Drop a count or a pending key."),

    spec(C::Motion, A::Move(M::Left), "left", Any(&[ch('h'), code(KeyCode::Left), code(KeyCode::Backspace)]), None, "Move left."),
    spec(C::Motion, A::Move(M::Down), "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Move down a line."),
    spec(C::Motion, A::Move(M::Up), "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Move up a line."),
    spec(C::Motion, A::Move(M::Right), "right", Any(&[ch('l'), code(KeyCode::Right), ch(' ')]), None, "Move right."),
    spec(C::Motion, A::Move(M::WordForward), "word_forward", Any(&[ch('w')]), None, "Move to the start of the next word."),
    spec(C::Motion, A::Move(M::WordBack), "word_back", Any(&[ch('b')]), None, "Move to the start of this or the previous word."),
    spec(C::Motion, A::Move(M::WordEnd), "word_end", Any(&[ch('e')]), None, "Move to the end of this or the next word."),
    spec(C::Motion, A::Move(M::BigWordForward), "big_word_forward", Any(&[ch('W')]), None, "Move to the next word, where a word is anything between spaces."),
    spec(C::Motion, A::Move(M::BigWordBack), "big_word_back", Any(&[ch('B')]), None, "Move back a word, where a word is anything between spaces."),
    spec(C::Motion, A::Move(M::BigWordEnd), "big_word_end", Any(&[ch('E')]), None, "Move to a word's end, where a word is anything between spaces."),
    spec(C::Motion, A::Move(M::LineStart), "line_start", Any(&[ch('0'), code(KeyCode::Home)]), None, "Move to the start of the line."),
    spec(C::Motion, A::Move(M::FirstNonBlank), "first_non_blank", Any(&[ch('^')]), None, "Move to the first character of the line that is not a space."),
    spec(C::Motion, A::Move(M::LineEnd), "line_end", Any(&[ch('$'), code(KeyCode::End)]), None, "Move to the end of the line."),
    spec(C::Motion, A::Move(M::Top), "top", Twice('g'), None, "Move to the first line."),
    spec(C::Motion, A::Move(M::Bottom), "bottom", Any(&[ch('G')]), None, "Move to the last line."),
    spec(C::Motion, A::Move(M::FindForward(' ')), "find_forward", Then('f', "f{char}"), None, "Move onto the next such character on the line."),
    spec(C::Motion, A::Move(M::FindBack(' ')), "find_back", Then('F', "F{char}"), None, "Move back onto such a character on the line."),
    spec(C::Motion, A::Move(M::TillForward(' ')), "till_forward", Then('t', "t{char}"), None, "Move to just before the next such character on the line."),
    spec(C::Motion, A::Move(M::TillBack(' ')), "till_back", Then('T', "T{char}"), None, "Move back to just after such a character on the line."),

    spec(C::Operator, A::Lines(O::Delete), "delete_lines", Any(&[ch('d')]), None, "After d: delete whole lines, as dd."),
    spec(C::Operator, A::Lines(O::Change), "change_lines", Any(&[ch('c')]), None, "After c: change whole lines, as cc."),
    spec(C::Operator, A::Lines(O::Yank), "yank_lines", Any(&[ch('y')]), None, "After y: copy whole lines, as yy."),
    spec(C::Operator, A::Object { around: false, kind: ' ' }, "inner_object", Then('i', "i{object}"), None, "Inside an object: w a word, W a word between spaces, p a paragraph, a quote ( \" ' ` ) or a bracket ( ( [ { < or b, B )."),
    spec(C::Operator, A::Object { around: true, kind: ' ' }, "around_object", Then('a', "a{object}"), None, "Around an object: the inside with its quotes or brackets, or a word with its space."),
    spec(C::Operator, A::Cancel, "cancel", Any(&[code(ESC)]), None, "Drop the operator."),

    spec(C::ComposerVisual, A::Operator(O::Delete), "delete", Any(&[ch('d'), ch('x'), code(KeyCode::Delete)]), Some("delete"), "Delete the selection."),
    spec(C::ComposerVisual, A::Operator(O::Change), "change", Any(&[ch('c'), ch('s')]), Some("change"), "Delete the selection and insert."),
    spec(C::ComposerVisual, A::Operator(O::Yank), "yank", Any(&[ch('y')]), Some("yank"), "Copy the selection."),
    spec(C::ComposerVisual, A::PasteAfter, "paste", Any(&[ch('p'), ch('P')]), None, "Replace the selection with what was copied."),
    spec(C::ComposerVisual, A::Join, "join", Any(&[ch('J')]), None, "Join the selected lines."),
    spec(C::ComposerVisual, A::ToggleCase, "toggle_case", Any(&[ch('~')]), None, "Switch the case of the selection."),
    spec(C::ComposerVisual, A::SwapEnds, "swap_ends", Any(&[ch('o')]), None, "Move the cursor to the other end of the selection."),
    spec(C::ComposerVisual, A::Object { around: false, kind: ' ' }, "inner_object", Then('i', "i{object}"), None, "Select inside an object, as after an operator."),
    spec(C::ComposerVisual, A::Object { around: true, kind: ' ' }, "around_object", Then('a', "a{object}"), None, "Select around an object, as after an operator."),
    spec(C::ComposerVisual, A::Visual, "visual", Any(&[ch('v')]), None, "Select characters, or leave if already selecting them."),
    spec(C::ComposerVisual, A::VisualLine, "visual_line", Any(&[ch('V')]), None, "Select whole lines, or leave if already selecting them."),
    spec(C::ComposerVisual, A::Cancel, "cancel", Any(&[code(ESC)]), Some("normal"), "Leave visual mode."),

    spec(C::Side, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Select the next decision or task."),
    spec(C::Side, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Select the previous decision or task."),
    spec(C::Side, A::Top, "top", Twice('g'), None, "Select the first row."),
    spec(C::Side, A::Bottom, "bottom", Any(&[ch('G')]), None, "Select the last row."),
    spec(C::Side, A::Choose, "open", Any(&[code(ENTER)]), Some("open"), "Open a decision's session, or a task's menu."),
    spec(C::Side, A::Details, "details", Any(&[ch('d')]), Some("details"), "Show what the task is doing."),
    spec(C::Side, A::Chat, "chat", Any(&[ch('c')]), Some("chat"), "Open the task's chat."),
    spec(C::Side, A::Unfold, "unfold", Any(&[ch('l'), code(KeyCode::Right)]), None, "Show the task's threads."),
    spec(C::Side, A::Fold, "fold", Any(&[ch('h'), code(KeyCode::Left)]), None, "Fold the task's threads away."),
    spec(C::Side, A::Leave, "leave", Any(&[code(ESC)]), Some("back"), "Go back to the conversation."),
    spec(C::Task, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Select the next row."),
    spec(C::Task, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Select the previous row."),
    spec(C::Task, A::Top, "top", Twice('g'), None, "Select the first row."),
    spec(C::Task, A::Bottom, "bottom", Any(&[ch('G')]), None, "Select the last row."),
    spec(C::Task, A::Choose, "open", Any(&[code(ENTER), ch('l')]), Some("open"), "Open the details, the chat or the thread selected."),
    spec(C::Task, A::Details, "details", Any(&[ch('d')]), Some("details"), "Show what the task is doing."),
    spec(C::Task, A::Chat, "chat", Any(&[ch('c')]), Some("chat"), "Open the task's chat."),
    spec(C::Task, A::Close, "close", Any(&[code(ESC), ch('q'), ch('h')]), Some("close"), "Close the menu."),
    spec(C::Details, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Scroll down."),
    spec(C::Details, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Scroll up."),
    spec(C::Details, A::Top, "top", Twice('g'), None, "Go to the top."),
    spec(C::Details, A::Bottom, "bottom", Any(&[ch('G')]), None, "Go to the end."),
    spec(C::Details, A::Chat, "chat", Any(&[ch('c')]), Some("chat"), "Open the chat these details belong to."),
    spec(C::Details, A::Close, "close", Any(&[code(ESC), ch('q'), ch('h')]), Some("close"), "Close the details."),
    spec(C::Picker, A::Down, "down", Any(&[code(KeyCode::Down), ctrl('n'), ctrl('j')]), None, "Select the next row."),
    spec(C::Picker, A::Up, "up", Any(&[code(KeyCode::Up), ctrl('p'), ctrl('k')]), None, "Select the previous row."),
    spec(C::Picker, A::Choose, "choose", Any(&[code(ENTER)]), Some("open"), "Open the selected row, or run the selected command."),
    spec(C::Picker, A::NewTab, "new_tab", Any(&[ctrl('t')]), Some("new tab"), "Open the selected bot or session in a new Rex tab. Without Rex, open it here."),
    spec(C::Picker, A::Close, "close", Any(&[code(ESC)]), Some("close"), "Close the picker."),
    spec(C::Help, A::Down, "down", Any(&[ch('j'), code(KeyCode::Down)]), None, "Scroll down."),
    spec(C::Help, A::Up, "up", Any(&[ch('k'), code(KeyCode::Up)]), None, "Scroll up."),
    spec(C::Help, A::Close, "close", Any(&[code(ESC), ch('q'), ch('?')]), Some("close"), "Close the key help."),
    spec(C::Global, A::OpenPicker, "picker", Any(&[ch('p'), ch(' ')]), Some("sessions"), "Switch to a session or bot, or start a session."),
    spec(C::Global, A::Palette, "palette", Any(&[ch('P'), ch(':')]), None, "Find and run any command."),
    spec(C::Global, A::ToggleSide, "tasks", Any(&[ch('t')]), Some("tasks"), "Show or hide the task pane."),
    spec(C::Global, A::FocusNext, "focus_next", Any(&[code(KeyCode::Tab)]), None, "Move focus to the next pane."),
    spec(C::Global, A::Help, "help", Any(&[ch('?')]), Some("keys"), "Show every key."),
    spec(C::Global, A::Quit, "quit", Any(&[ch('q')]), Some("quit"), "Quit bot. The daemon and its sessions keep running."),
];

/// The key text shown in help and the options bar.
pub fn key_label(keys: Keys) -> String {
    match keys {
        Keys::Any(keys) => keys.iter().map(|k| name(*k)).collect::<Vec<_>>().join(" "),
        Keys::Twice(c) => format!("{c}{c}"),
        Keys::Then(_, label) => label.to_owned(),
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
        KeyCode::Backspace => "bs".to_owned(),
        KeyCode::Delete => "del".to_owned(),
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
    } else if mods.contains(KeyModifiers::SHIFT) {
        format!("shift-{base}")
    } else if mods.contains(KeyModifiers::ALT) {
        format!("alt-{base}")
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
            Keys::Then(c, _) if pending == Some(c) => {
                if let KeyCode::Char(typed) = key.code
                    && mods.is_empty()
                {
                    return Match::Action(spec.action.with_char(typed));
                }
            }
            Keys::Then(c, _)
                if pending.is_none() && key.code == KeyCode::Char(c) && mods.is_empty() =>
            {
                prefix = true;
            }
            Keys::Twice(_) | Keys::Then(..) => {}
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
        for context in Context::ALL {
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
    fn a_find_takes_the_next_character() {
        assert_eq!(lookup(C::Motion, key('f'), None), Match::Pending('f'));
        assert_eq!(
            lookup(C::Motion, key('x'), Some('f')),
            Match::Action(A::Move(M::FindForward('x')))
        );
        let shifted = KeyEvent::new(KeyCode::Char('Q'), KeyModifiers::SHIFT);
        assert_eq!(
            lookup(C::Motion, shifted, Some('t')),
            Match::Action(A::Move(M::TillForward('Q')))
        );
    }

    #[test]
    fn every_context_is_listed() {
        for spec in ACTIONS {
            assert!(Context::ALL.contains(&spec.context), "{}", spec.name);
        }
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
