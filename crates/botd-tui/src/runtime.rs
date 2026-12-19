//! The runtime: the terminal, the event loop and the effects.

use std::io::{self, Stdout};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use botd_client::domain::{
    ItemId, ProjectCommand, ProjectId, ThreadCommand, ThreadId, TurnId, UserMessage,
};
use botd_client::protocol::{CommandOutcome, ProjectSummary};
use botd_client::{Client, CommandError, Subscription, ThreadMirror, command_id};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    supports_keyboard_enhancement,
};
use tokio::sync::mpsc;

use crate::model::{Command, Data, Effect, Event, Model};
use crate::theme::Look;
use crate::tools::{Folder, Launch, Tools};

/// How often a working task's spinner turns.
const SPIN: Duration = Duration::from_millis(100);

/// Whether the terminal took the keyboard protocol that reports
/// shift-enter, so it is undone on the way out.
static ENHANCED_KEYS: AtomicBool = AtomicBool::new(false);

/// Runs the TUI on `client` until the user quits. `home` is the project
/// folder offered first for a new session.
pub async fn run(client: Client, home: String, look: Look, tools: Tools) -> io::Result<()> {
    run_on(client, home, None, look, tools).await
}

/// Runs the TUI with `thread` on screen, or with the picker open when
/// there is none.
pub async fn run_on(
    client: Client,
    home: String,
    thread: Option<ThreadId>,
    look: Look,
    tools: Tools,
) -> io::Result<()> {
    let mut terminal = Screen::enter()?;
    let (events, mut inbox) = mpsc::unbounded_channel();
    read_input(events.clone());
    let mut shell = client.subscribe_shell();
    let mut status = client.status();
    let mut connection = status.borrow().clone();
    let mut followed: Option<(ThreadId, Subscription<ThreadMirror>)> = None;
    let size = terminal.0.size()?;
    let mut model = Model::new(home, (size.width, size.height));
    model.look = look;
    model.tools = tools;
    if let Some(thread) = thread {
        model.screen = crate::Screen::Thread(thread);
        model.overlay = None;
    }
    // One clock for the spinner, so other events do not hold it back.
    let mut spin = tokio::time::interval(SPIN);
    spin.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut hangup = signal(tokio::signal::unix::SignalKind::hangup())?;
    let mut terminate = signal(tokio::signal::unix::SignalKind::terminate())?;

    loop {
        // Only the thread on screen is subscribed.
        if followed.as_ref().map(|(id, _)| *id) != model.thread() {
            followed = model.thread().map(|id| (id, client.subscribe_thread(id)));
        }
        let spinning = {
            let shell_view = shell.view();
            let thread_view = followed.as_ref().map(|(_, s)| s.view());
            let data = Data {
                shell: &shell_view,
                thread: thread_view.as_deref(),
                status: &connection,
            };
            if let Some(folder) = crate::tools::folder(&model, &data) {
                let found = look_at(&folder);
                model.folders.insert(folder, found);
            }
            terminal
                .0
                .draw(|frame| crate::view::render(frame, &model, &data))?;
            crate::view::animating(&model, &data)
        };
        let event = tokio::select! {
            event = inbox.recv() => event,
            changed = shell.changed() => changed.ok().map(|()| Event::Changed),
            changed = async {
                match &mut followed {
                    Some((_, subscription)) => subscription.changed().await,
                    None => std::future::pending().await,
                }
            } => changed.ok().map(|()| Event::Changed),
            changed = status.changed() => changed.ok().map(|()| Event::Changed),
            _ = spin.tick(), if spinning => Some(Event::Tick),
            _ = hangup.recv() => None,
            _ = terminate.recv() => None,
        };
        let Some(event) = event else { break };
        connection = status.borrow().clone();
        let (effects, projects) = {
            let shell_view = shell.view();
            let thread_view = followed.as_ref().map(|(_, s)| s.view());
            let data = Data {
                shell: &shell_view,
                thread: thread_view.as_deref(),
                status: &connection,
            };
            let effects = crate::update(&mut model, event, &data);
            let projects = data.shell().map(|s| s.projects.clone()).unwrap_or_default();
            (effects, projects)
        };
        for effect in effects {
            match effect {
                Effect::Tool(launch) => {
                    if let Err(reason) = hand_over(&mut terminal, launch).await {
                        let _ = events.send(Event::Failed(reason));
                    }
                }
                effect => perform(&client, effect, &events, &projects),
            }
        }
        if model.quit {
            break;
        }
    }
    Ok(())
}

fn signal(kind: tokio::signal::unix::SignalKind) -> io::Result<tokio::signal::unix::Signal> {
    tokio::signal::unix::signal(kind)
}

/// Asks the input thread to stop reading, so a tool gets the keys.
static PAUSED: AtomicBool = AtomicBool::new(false);
/// The input thread is not reading.
static PARKED: AtomicBool = AtomicBool::new(false);
/// How long the input thread waits for a key before it looks at
/// [`PAUSED`] again.
const INPUT_POLL: Duration = Duration::from_millis(50);

/// Reads terminal input on its own thread, which blocks, and forwards it.
/// It stops reading while a tool has the terminal.
fn read_input(events: mpsc::UnboundedSender<Event>) {
    std::thread::spawn(move || {
        loop {
            if PAUSED.load(Ordering::SeqCst) {
                PARKED.store(true, Ordering::SeqCst);
                std::thread::sleep(INPUT_POLL);
                continue;
            }
            PARKED.store(false, Ordering::SeqCst);
            match event::poll(INPUT_POLL) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(_) => return,
            }
            let event = match event::read() {
                Ok(event::Event::Key(key)) => Event::Key(key),
                Ok(event::Event::Mouse(mouse)) => Event::Mouse(mouse),
                Ok(event::Event::Paste(text)) => Event::Paste(text),
                Ok(event::Event::Resize(width, height)) => Event::Resize(width, height),
                Ok(_) => continue,
                Err(_) => return,
            };
            if events.send(event).is_err() {
                return;
            }
        }
    });
}

/// What is at `folder` on this machine.
fn look_at(folder: &str) -> Folder {
    let path = Path::new(folder);
    if !path.is_dir() {
        Folder::Absent
    } else if path.join(".git").exists() {
        Folder::Git
    } else {
        Folder::Plain
    }
}

/// Gives the whole terminal to a tool until it exits, then takes it back.
/// The terminal is restored to the TUI's modes however the tool exits.
async fn hand_over(terminal: &mut Screen, launch: Launch) -> Result<(), String> {
    PAUSED.store(true, Ordering::SeqCst);
    while !PARKED.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    restore();
    let Launch { command, folder } = launch;
    let shown = command.clone();
    let status = tokio::task::spawn_blocking(move || {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(&command)
            .current_dir(&folder)
            .status()
    })
    .await;
    let entered = terminal.modes();
    PAUSED.store(false, Ordering::SeqCst);
    entered.map_err(|e| format!("taking the terminal back failed: {e}"))?;
    match status {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("`{shown}` exited with {status}")),
        Ok(Err(e)) => Err(format!("`{shown}` could not start: {e}")),
        Err(e) => Err(format!("`{shown}` failed: {e}")),
    }
}

/// The terminal in full-screen raw mode, restored when dropped and on a
/// panic.
struct Screen(Terminal<CrosstermBackend<Stdout>>);

impl Screen {
    fn enter() -> io::Result<Self> {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
        let mut screen = Self(Terminal::new(CrosstermBackend::new(io::stdout()))?);
        screen.modes()?;
        Ok(screen)
    }

    /// Puts the terminal in the TUI's modes and has the next frame draw
    /// every cell, as at start and after a tool gives the terminal back.
    fn modes(&mut self) -> io::Result<()> {
        if let Err(e) = Self::enter_modes() {
            restore();
            return Err(e);
        }
        self.0.clear()
    }

    fn enter_modes() -> io::Result<()> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        // Optional: without them keys still reach every action.
        let _ = execute!(io::stdout(), EnableMouseCapture);
        let _ = execute!(io::stdout(), EnableBracketedPaste);
        // Shift-enter reaches the TUI only through the keyboard protocol
        // kitty, Ghostty, WezTerm, foot and Rex share. Without it, alt-enter
        // and ^j still start a new line.
        if supports_keyboard_enhancement().unwrap_or(false)
            && execute!(
                io::stdout(),
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )
            .is_ok()
        {
            ENHANCED_KEYS.store(true, Ordering::SeqCst);
        }
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        restore();
        let _ = self.0.show_cursor();
    }
}

fn restore() {
    if ENHANCED_KEYS.swap(false, Ordering::SeqCst) {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    }
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        ratatui::crossterm::cursor::Show
    );
    let _ = disable_raw_mode();
}

fn new_id() -> uuid::Uuid {
    uuid::Uuid::now_v7()
}

/// Performs one effect in the background, reporting back as an event.
fn perform(
    client: &Client,
    effect: Effect,
    events: &mpsc::UnboundedSender<Event>,
    projects: &[ProjectSummary],
) {
    let client = client.clone();
    let events = events.clone();
    match effect {
        Effect::Send { thread, command } => {
            tokio::spawn(async move {
                let unsent = match &command {
                    Command::Message(text) => Some(text.clone()),
                    _ => None,
                };
                let (what, command) = match command {
                    Command::Message(text) => (
                        "sending the message",
                        ThreadCommand::SendMessage {
                            turn: TurnId::from_uuid(new_id()),
                            item: ItemId::from_uuid(new_id()),
                            message: UserMessage {
                                text,
                                attachments: Vec::new(),
                            },
                        },
                    ),
                    Command::Answer { request, answer } => (
                        "answering",
                        ThreadCommand::AnswerRequest { request, answer },
                    ),
                    Command::Decide { decision, answer } => (
                        "answering",
                        ThreadCommand::AnswerDecision { decision, answer },
                    ),
                    Command::Interrupt(turn) => ("interrupting", ThreadCommand::Interrupt { turn }),
                };
                let outcome = client.thread_command(thread, command_id(), command).await;
                if let Err(reason) = accepted(what, outcome) {
                    let event = match unsent {
                        Some(text) => Event::Unsent {
                            thread,
                            text,
                            reason,
                        },
                        None => Event::Failed(reason),
                    };
                    let _ = events.send(event);
                }
            });
        }
        Effect::Start {
            root,
            title,
            prompt,
        } => {
            let projects = projects.to_vec();
            tokio::spawn(async move {
                let event = match start(&client, &root, title, prompt, &projects).await {
                    Ok(thread) => Event::Started { root, thread },
                    Err(e) => Event::Failed(e),
                };
                let _ = events.send(event);
            });
        }
        // The event loop hands the terminal over itself.
        Effect::Tool(_) => {}
    }
}

fn accepted(what: &str, outcome: Result<CommandOutcome, CommandError>) -> Result<(), String> {
    match outcome {
        Ok(CommandOutcome::Accepted { .. }) => Ok(()),
        Ok(CommandOutcome::Rejected { rejection }) => {
            Err(format!("{what} was refused: {rejection}"))
        }
        Err(e) => Err(format!("{what} failed: {e}")),
    }
}

/// Registers the project if the server lacks it, creates the session and
/// sends its first message, as `bot new` does.
async fn start(
    client: &Client,
    root: &str,
    title: String,
    prompt: String,
    projects: &[ProjectSummary],
) -> Result<ThreadId, String> {
    // Asked each time: the defaults are live configuration.
    let root = resolve(root)?;
    let root_text = root.to_string_lossy().into_owned();
    // The folder's settings may pick the profile, so ask for the project's.
    let server = client
        .describe_server_for(Some(botd_client::domain::ProjectSelector::Path {
            path: root_text.clone(),
        }))
        .await
        .map_err(|e| format!("asking the server for its defaults failed: {e}"))?;
    let profile = server
        .defaults
        .profile
        .ok_or("the server has no profile to run a session on")?;
    let project = if let Some(known) = projects.iter().find(|p| Path::new(&p.root) == root) {
        known.id
    } else {
        let id = ProjectId::from_uuid(new_id());
        let create = ProjectCommand::Create {
            title: root
                .file_name()
                .map_or_else(|| root_text.clone(), |n| n.to_string_lossy().into_owned()),
            root: root_text,
        };
        accepted(
            "registering the project",
            client.project_command(id, command_id(), create).await,
        )?;
        id
    };
    let thread = ThreadId::from_uuid(new_id());
    let create = ThreadCommand::Create {
        spec: botd_client::domain::ThreadSpec {
            project,
            title,
            profile,
            model: server.defaults.model,
            permission_mode: server.defaults.permission_mode,
            tools: botd_client::domain::Tools::all(),
            origin: botd_client::domain::ThreadOrigin::Session,
            ask_before: Vec::new(),
            opened_by: None,
        },
    };
    accepted(
        "starting the session",
        client.thread_command(thread, command_id(), create).await,
    )?;
    let send = ThreadCommand::SendMessage {
        turn: TurnId::from_uuid(new_id()),
        item: ItemId::from_uuid(new_id()),
        message: UserMessage {
            text: prompt,
            attachments: Vec::new(),
        },
    };
    accepted(
        "sending the first message",
        client.thread_command(thread, command_id(), send).await,
    )?;
    Ok(thread)
}

/// The folder a typed path names, with `~` for the home folder.
fn resolve(root: &str) -> Result<PathBuf, String> {
    let path = match root.strip_prefix('~') {
        Some(rest) => {
            let home = std::env::var_os("HOME").ok_or("HOME is not set, so ~ means nothing")?;
            PathBuf::from(home).join(rest.trim_start_matches('/'))
        }
        None => PathBuf::from(root),
    };
    let path = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if path.is_dir() {
        Ok(path)
    } else {
        Err(format!("{} is not a folder", path.display()))
    }
}
