//! The TUI's state, the events that change it and the effects it asks for.
//!
//! The model holds only what the user did: what is on screen, where focus
//! is, cursors, drafts. What the server holds is read from the client's
//! mirrors each time, through [`Data`], and never copied in.

use std::collections::{HashMap, HashSet};

use botd_client::domain::{DecisionAnswer, DecisionId, RequestAnswer, RequestId, ThreadId, TurnId};
use botd_client::{ShellMirror, Status, ThreadMirror, View};
use ratatui::crossterm::event::{KeyEvent, MouseEvent};

use crate::tasks::{CardId, Target};
use crate::theme::Look;
use crate::tools::{Folder, Launch, ToolKind, Tools};

/// Where the main pane is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Nothing chosen yet.
    Empty,
    /// A session not yet created: it is created with its first message.
    Draft {
        root: String,
        /// The first message, once sent, while the server creates the
        /// session.
        starting: Option<String>,
    },
    /// A session the server has.
    Thread(ThreadId),
}

/// Which pane keys go to when no overlay is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Transcript,
    Composer(Mode),
    Side,
}

/// The composer's vim mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Insert,
    Normal,
    /// Selecting from `anchor`, a byte offset, to the cursor: characters,
    /// or whole lines when `lines`.
    Visual {
        anchor: usize,
        lines: bool,
    },
}

/// What floats over the panes, taking keys first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overlay {
    Picker(Picker),
    Help {
        scroll: u16,
    },
    /// What a task offers: its details, its chat and its threads.
    Task {
        card: CardId,
        selected: usize,
    },
    /// A task's or a thread's details.
    Details {
        target: Target,
        scroll: u16,
    },
}

/// What a picker lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum List {
    /// Sessions and bots to switch to, and projects to start a session in.
    #[default]
    Sessions,
    /// The command palette: every action.
    Commands,
    /// The thread's changed files, to open in a tool that takes `{file}`.
    Files(ToolKind),
}

/// The picker's query and the selected row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picker {
    pub query: String,
    pub selected: usize,
    /// What the picker lists.
    pub list: List,
}

/// A composer's text and cursor, a byte offset on a char boundary, with
/// its undo history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub cursor: usize,
    pub undo: Vec<(String, usize)>,
    pub redo: Vec<(String, usize)>,
    /// The column `j` and `k` keep across shorter lines, as vim's
    /// curswant. `usize::MAX` after `$` means the end of each line.
    pub column: Option<usize>,
}

/// What `y`, `d` and `c` last took, for `p` to put back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Register {
    pub text: String,
    /// Whole lines, which paste on their own lines.
    pub lines: bool,
}

/// Which draft the composer edits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DraftKey {
    Thread(ThreadId),
    New(String),
}

/// The terminal the TUI runs in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Host {
    /// Any terminal: tools take over the screen, threads open here.
    #[default]
    Plain,
    /// Rex: tools open in splits and threads in new tabs.
    Rex,
}

/// The vim input state: a count being typed, a pending prefix key, and an
/// operator waiting for its motion with the count typed before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Vim {
    pub count: Option<u32>,
    pub pending: Option<char>,
    pub operator: Option<(crate::action::Operator, u32)>,
}

#[derive(Clone, Debug)]
pub struct Model {
    /// The project of the directory the TUI started in, offered first
    /// for a new session.
    pub home: String,
    pub screen: Screen,
    pub focus: Focus,
    pub overlay: Option<Overlay>,
    /// Lines scrolled up from the end of the transcript. 0 follows it.
    pub scroll: u16,
    /// The selected decision or task in the task pane, decisions first.
    pub side_selected: usize,
    /// How many decisions the pane listed last, so the selection can
    /// follow its task when decisions come and go.
    pub seen_decisions: Option<usize>,
    /// Tasks whose thread tree is folded away.
    pub folded: HashSet<CardId>,
    /// The frame of the working tasks' spinners.
    pub spin: u8,
    /// The task pane is toggled away from its default for the width:
    /// hidden when wide, open over the main pane when narrow.
    pub side_toggled: bool,
    pub drafts: HashMap<DraftKey, Draft>,
    pub vim: Vim,
    /// The pane prefix was pressed: the next key is looked up among the
    /// pane keys.
    pub panes: bool,
    pub register: Register,
    pub look: Look,
    /// The commands `[tools]` names.
    pub tools: Tools,
    /// The terminal the TUI runs in.
    pub host: Host,
    /// What the runtime found at each thread folder it looked at.
    pub folders: HashMap<String, Folder>,
    pub size: (u16, u16),
    /// The open request last seen, so a new one can take focus once.
    pub seen_request: Option<RequestId>,
    /// The agent's question the composer answers, chosen in the task
    /// pane. The next message sent on its thread is the answer.
    pub answering: Option<DecisionId>,
    /// The last failure, shown until the next key.
    pub notice: Option<String>,
    pub quit: bool,
}

impl Model {
    /// The model at startup: the picker open over an empty screen.
    pub fn new(home: String, size: (u16, u16)) -> Self {
        Self {
            home,
            screen: Screen::Empty,
            focus: Focus::Transcript,
            overlay: Some(Overlay::Picker(Picker::default())),
            scroll: 0,
            side_selected: 0,
            seen_decisions: None,
            answering: None,
            folded: HashSet::new(),
            spin: 0,
            side_toggled: false,
            drafts: HashMap::new(),
            vim: Vim::default(),
            panes: false,
            register: Register::default(),
            look: Look::default(),
            tools: Tools::default(),
            folders: HashMap::new(),
            host: Host::Plain,
            size,
            seen_request: None,
            notice: None,
            quit: false,
        }
    }

    pub fn thread(&self) -> Option<ThreadId> {
        match self.screen {
            Screen::Thread(id) => Some(id),
            _ => None,
        }
    }

    pub fn draft_key(&self) -> Option<DraftKey> {
        match &self.screen {
            Screen::Empty
            | Screen::Draft {
                starting: Some(_), ..
            } => None,
            Screen::Draft { root, .. } => Some(DraftKey::New(root.clone())),
            Screen::Thread(id) => Some(DraftKey::Thread(*id)),
        }
    }

    pub fn draft(&self) -> Option<&Draft> {
        self.draft_key().and_then(|k| self.drafts.get(&k))
    }
}

/// What the runtime feeds the update function.
#[derive(Clone, Debug)]
pub enum Event {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize(u16, u16),
    /// The terminal gained (`true`) or lost focus.
    Focus(bool),
    /// The server told this front end about something.
    Notified(botd_client::protocol::Notification),
    /// A mirror or the connection status changed.
    Changed,
    /// The next spinner frame is due. The runtime sends it only while a
    /// task on screen is working.
    Tick,
    /// The session the runtime created for a draft.
    Started {
        root: String,
        thread: ThreadId,
    },
    /// A command failed; the text says what and why.
    Failed(String),
    /// A message to `thread` was not sent: `text` goes back to its
    /// composer, and `reason` says why.
    Unsent {
        thread: ThreadId,
        text: String,
        reason: String,
    },
}

/// What the update function asks the runtime to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Send {
        thread: ThreadId,
        command: Command,
    },
    /// Registers the project if the server lacks it, creates a session in
    /// it and sends it `prompt`, then reports [`Event::Started`].
    Start {
        root: String,
        title: String,
        prompt: String,
    },
    /// Hands the terminal, or a Rex split, to an external tool.
    Tool(Launch),
    /// Runs this command in a new Rex tab.
    NewTab(Vec<String>),
}

/// A thread command, before the runtime mints its ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Message(String),
    Answer {
        request: RequestId,
        answer: RequestAnswer,
    },
    /// Answers a decision an agent raised.
    Decide {
        decision: DecisionId,
        answer: DecisionAnswer,
    },
    Interrupt(TurnId),
}

/// What the server holds, as the client mirrors it, borrowed for one
/// update or one frame.
#[derive(Clone, Copy)]
pub struct Data<'a> {
    pub shell: &'a View<ShellMirror>,
    /// The view of the thread on screen, once its subscription is open.
    pub thread: Option<&'a View<ThreadMirror>>,
    pub status: &'a Status,
}

impl<'a> Data<'a> {
    pub fn shell(&self) -> Option<&'a botd_client::protocol::ShellSnapshot> {
        self.shell.mirror.as_ref().map(|m| &m.shell)
    }

    /// The thread's mirror, if it is the one on screen.
    pub fn mirror(&self, model: &Model) -> Option<&'a ThreadMirror> {
        let id = model.thread()?;
        self.thread
            .and_then(|v| v.mirror.as_ref())
            .filter(|m| m.stream.id() == id)
    }
}
