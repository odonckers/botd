//! `bot new`, a scripted client of a local server,
//! and bare `bot`, the TUI.

use std::ffi::OsString;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::Duration;

use botd_client::domain::{
    CommandId, ItemId, ProjectCommand, ProjectId, ProjectSelector, ThreadCommand, ThreadId, TurnId,
    UserMessage,
};
use botd_client::protocol::{CommandOutcome, Role, ShellSnapshot, ThreadSummary};
use botd_client::{
    AutoStart, Client, CommandError, ConnectOptions, Host, HostError, LOCAL, Route, SyncState,
    command_id,
};
use botd_config::value::MemoryServer;
use botd_config::{Config, Dir, Location, XdgPaths};
use clap::Args;

use crate::exit;

/// How long a command waits for the server's state.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Args)]
pub struct New {
    /// The project folder. Defaults to the git repository around the
    /// current directory, or the directory itself.
    #[arg(long)]
    project: Option<PathBuf>,
    /// The session's title. Defaults to the start of the prompt.
    #[arg(long)]
    title: Option<String>,
    /// The first message. Read from standard input when it is not a
    /// terminal and no words are given.
    prompt: Vec<String>,
}

/// A failure, already reported, as the exit code to return.
pub(crate) struct Failed(pub(crate) ExitCode);

pub(crate) fn fail(message: impl std::fmt::Display) -> Failed {
    eprintln!("bot: {message}");
    Failed(ExitCode::from(exit::FAILURE))
}

pub(crate) fn run(
    flags: &[String],
    body: impl AsyncFnOnce(Client) -> Result<(), Failed>,
) -> ExitCode {
    run_configured(flags, async move |client, _, _| body(client).await)
}

/// Like [`run`], with this machine's paths and configuration for the body.
pub(crate) fn run_configured(
    flags: &[String],
    body: impl AsyncFnOnce(Client, XdgPaths, Config) -> Result<(), Failed>,
) -> ExitCode {
    let (paths, config) = match crate::serve::load("bot", flags) {
        Ok((paths, effective)) => (paths, effective.config),
        Err(code) => return code,
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => return fail(format!("starting the async runtime: {e}")).0,
    };
    runtime.block_on(async {
        let options = match options(&paths, &config) {
            Ok(options) => options,
            Err(e) => return fail(e).0,
        };
        let client = match Client::connect(options).await {
            Ok(client) => client,
            Err(e) => return fail(e).0,
        };
        match body(client, paths, config).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(Failed(code)) => code,
        }
    })
}

/// The host `--host` named for this run, set once by `main`.
static HOST: OnceLock<String> = OnceLock::new();
/// The `-c` flags of this run, for [`remote_host`].
static FLAGS: OnceLock<Vec<String>> = OnceLock::new();
/// The host this run reaches when it is not this machine's daemon.
static REMOTE: OnceLock<Option<String>> = OnceLock::new();

/// Sets the host every command of this run connects to, in place of the
/// default host.
pub fn choose_host(name: Option<String>, flags: &[String]) {
    if let Some(name) = name {
        let _ = HOST.set(name);
    }
    let _ = FLAGS.set(flags.to_vec());
}

/// The name of the host this run connects to, when that is not `local`:
/// one named with `--host`, or one with `default = true`. A configuration
/// that does not load counts as local here; the command reports it.
pub(crate) fn remote_host() -> Option<String> {
    REMOTE
        .get_or_init(|| {
            let paths = XdgPaths::from_env().ok()?;
            let flags = FLAGS.get().map_or(&[][..], Vec::as_slice);
            let config = crate::config::load(&paths, flags).ok()?.config;
            let host = Host::pick(&config, &paths, HOST.get().map(String::as_str)).ok()?;
            (host.name != LOCAL).then_some(host.name)
        })
        .clone()
}

/// Refuses a command that works on this machine only, when `--host` named
/// another. A default host elsewhere does not move it: it acts here.
pub fn this_machine_only(command: &str) -> Result<(), ExitCode> {
    match HOST.get().filter(|name| *name != LOCAL) {
        Some(host) => Err(fail(format!(
            "`bot {command}` works on this machine only; run it on `{host}` itself, as `ssh <machine> bot {command}`"
        ))
        .0),
        None => Ok(()),
    }
}

/// The routes of the chosen host, and how to start a server on a socket
/// route when none runs.
fn options(paths: &XdgPaths, config: &Config) -> Result<ConnectOptions, HostError> {
    let host = Host::pick(config, paths, HOST.get().map(String::as_str))?;
    let socket = host
        .routes
        .iter()
        .find_map(|route| match route {
            Route::Socket(path) => Some(path.clone()),
            Route::Bridge(_) | Route::Tcp(_) => None,
        })
        .unwrap_or_else(|| paths.path(Location::Socket));
    Ok(ConnectOptions {
        autostart: host
            .autostart
            .then(|| autostart(paths, config, &socket))
            .flatten(),
        routes: host.routes,
        name: format!("bot {}", env!("CARGO_PKG_VERSION")),
    })
}

/// How to start the `botd` installed beside this executable in the
/// background, when one is. When no botd answers on `socket`, the bots
/// remember with botd-mem, and botd-mem has no user service to start it,
/// `botd-mem serve` from `PATH` is started first, so a first `bot` has
/// memory without one.
pub(crate) fn autostart(paths: &XdgPaths, config: &Config, socket: &Path) -> Option<AutoStart> {
    let botd = beside("botd")?;
    let has_service = std::env::var_os("HOME").is_some_and(|home| {
        crate::service::Unit::BotdMem
            .path(Path::new(&home))
            .exists()
    });
    if matches!(config.memory.server, MemoryServer::BotdMem)
        && !has_service
        && !answers(socket)
        && !answers(&paths.path(Location::MemorySocket))
    {
        // botd works without memory and says so, so a failed start, or no
        // botd-mem on PATH, is left to `botd status` to show.
        let mut start = in_background(PathBuf::from("botd-mem"), paths, "botd-mem.log");
        start.args = vec![OsString::from("serve")];
        let _ = start.spawn();
    }
    Some(in_background(botd, paths, "server.log"))
}

/// Starts `program` detached, logging to `log` in botd's log folder.
fn in_background(program: PathBuf, paths: &XdgPaths, log: &str) -> AutoStart {
    AutoStart {
        program,
        args: Vec::new(),
        // The directories that place the socket, and nothing else of
        // this process's environment.
        env: [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
            "XDG_RUNTIME_DIR",
        ]
        .iter()
        .filter_map(|k| std::env::var_os(k).map(|v| (OsString::from(k), v)))
        .collect(),
        log: Some(paths.dir(Dir::State).join("log").join(log)),
    }
}

/// Whether a daemon takes a connection on `socket`.
fn answers(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

/// The command `name` installed beside this executable, as `bot` and `botd`
/// are installed together.
fn beside(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let program = exe.with_file_name(name);
    program.is_file().then_some(program)
}

/// The shell, once its first snapshot arrived.
pub(crate) async fn shell(client: &Client) -> Result<ShellSnapshot, Failed> {
    try_shell(client).await.map_err(fail)
}

/// The shell as [`shell`] reads it, with the reason in place of a printed
/// failure, for a caller that can do without it.
pub(crate) async fn try_shell(client: &Client) -> Result<ShellSnapshot, String> {
    let mut shell = client.subscribe_shell();
    let view = tokio::time::timeout(
        PATIENCE,
        shell.wait_for(|v| v.sync == SyncState::Live || matches!(v.sync, SyncState::Failed(_))),
    )
    .await
    .map_err(|_| "the server sent no shell snapshot".to_owned())?
    .map_err(|_| "the connection closed".to_owned())?;
    match (&view.sync, &view.mirror) {
        (SyncState::Failed(e), _) => Err(e.clone()),
        (_, Some(mirror)) => Ok(mirror.shell.clone()),
        (_, None) => Err("the server sent no shell snapshot".to_owned()),
    }
}

pub(crate) fn accepted(
    what: &str,
    outcome: Result<CommandOutcome, botd_client::CommandError>,
) -> Result<(), Failed> {
    match outcome {
        Ok(CommandOutcome::Accepted { .. }) => Ok(()),
        Ok(CommandOutcome::Rejected { rejection }) => {
            Err(fail(format!("{what} was refused: {rejection}")))
        }
        Err(e) => Err(fail(format!("{what}: {e}"))),
    }
}

/// How many times a command is sent under one id before the person is told.
const TRIES: u32 = 3;
/// The wait before a command is sent again.
const RETRY_PAUSE: Duration = Duration::from_millis(500);

/// Sends a command under `id`, and again under the same id while the
/// connection drops before the server answers, so a retry stores nothing
/// twice. A command that still has no answer is reported with the id to give
/// `--command-id`, so the person can try again the same way.
pub(crate) async fn retried<T>(
    what: &str,
    id: CommandId,
    send: impl AsyncFn() -> Result<T, CommandError>,
) -> Result<T, Failed> {
    let mut tried = 0;
    loop {
        tried += 1;
        match send().await {
            Ok(done) => return Ok(done),
            Err(CommandError::OutcomeUnknown | CommandError::NotConnected) if tried < TRIES => {
                tokio::time::sleep(RETRY_PAUSE).await;
            }
            Err(CommandError::OutcomeUnknown) => {
                return Err(fail(format!(
                    "{what}: the connection dropped before the server answered; \
                     run it again with `--command-id {id}` and it is done once"
                )));
            }
            Err(e) => return Err(fail(format!("{what}: {e}"))),
        }
    }
}

pub(crate) fn new_id() -> uuid::Uuid {
    uuid::Uuid::now_v7()
}

pub fn new(args: New, flags: &[String]) -> ExitCode {
    let prompt = match prompt(&args.prompt) {
        Ok(prompt) => prompt,
        Err(e) => return fail(format!("reading the prompt: {e}")).0,
    };
    let root = match project_folder(args.project.as_deref()) {
        Ok(root) => root,
        Err(e) => return fail(e).0,
    };
    run(flags, async move |client| {
        if client.role() == Role::Agent {
            return crate::agent_session::new(&client, &root, args.title, prompt).await;
        }
        let root_text = root.to_string_lossy().into_owned();
        // The folder's settings may pick the profile, so ask for the
        // defaults of this project, not the server's own.
        let info = client
            .describe_server_for(Some(ProjectSelector::Path {
                path: root_text.clone(),
            }))
            .await
            .map_err(fail)?;
        let profile = info
            .defaults
            .profile
            .ok_or_else(|| fail("the server has no profile to run a session on"))?;
        let shell = shell(&client).await?;
        let project = ensure_project(&client, &shell, &root).await?;
        let thread = ThreadId::from_uuid(new_id());
        let title = args
            .title
            .clone()
            .unwrap_or_else(|| botd_tui::title_from(prompt.as_deref().unwrap_or("")));
        let create = ThreadCommand::Create {
            spec: botd_client::domain::ThreadSpec {
                project,
                title,
                profile,
                model: info.defaults.model.clone(),
                permission_mode: info.defaults.permission_mode,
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
        if let Some(text) = prompt {
            let send = ThreadCommand::SendMessage {
                turn: TurnId::from_uuid(new_id()),
                item: ItemId::from_uuid(new_id()),
                message: UserMessage {
                    text,
                    attachments: Vec::new(),
                },
            };
            accepted(
                "sending the prompt",
                client.thread_command(thread, command_id(), send).await,
            )?;
        }
        println!("{thread}");
        eprintln!("started a session in {root_text}");
        Ok(())
    })
}

/// The project rooted at `root`, registered first if the server lacks it.
/// It is named for the root's last component.
pub(crate) async fn ensure_project(
    client: &Client,
    shell: &ShellSnapshot,
    root: &Path,
) -> Result<ProjectId, Failed> {
    if let Some(known) = shell.projects.iter().find(|p| Path::new(&p.root) == root) {
        return Ok(known.id);
    }
    let root_text = root.to_string_lossy().into_owned();
    let id = ProjectId::from_uuid(new_id());
    let title = root
        .file_name()
        .map_or_else(|| root_text.clone(), |n| n.to_string_lossy().into_owned());
    let create = ProjectCommand::Create {
        title,
        root: root_text,
    };
    accepted(
        "registering the project",
        client.project_command(id, command_id(), create).await,
    )?;
    Ok(id)
}

#[derive(Args)]
pub struct Attach {
    /// The bot to open: its standing thread.
    #[arg(conflicts_with_all = ["session", "thread"])]
    bot: Option<String>,
    /// The session to open: its id, or a unique prefix of it.
    #[arg(long, value_name = "ID", conflicts_with = "thread")]
    session: Option<String>,
    /// The thread to open: its id, or a unique prefix of it.
    #[arg(long, value_name = "ID")]
    thread: Option<String>,
}

/// `bot attach`: the TUI on the bot, session or thread the command names,
/// or as bare `bot` opens it when it names none. A session or a bot opens
/// with its own project as home, so what the instance shows never depends
/// on the directory it ran in.
pub fn attach(args: Attach, flags: &[String]) -> ExitCode {
    let target = match (args.bot, args.session, args.thread) {
        (Some(bot), _, _) => Target::Bot(bot),
        (None, Some(session), _) => Target::Thread(session, Scope::Sessions),
        (None, None, Some(thread)) => Target::Thread(thread, Scope::Threads),
        (None, None, None) => return tui(flags),
    };
    run_configured(flags, async move |client, _, config| {
        let shell = shell(&client).await?;
        let (thread, home) = match &target {
            Target::Bot(name) => crate::bots::standing(&shell, name)?,
            Target::Thread(wanted, scope) => {
                let thread = find(&shell, wanted, *scope)?;
                let home = home_of(&shell, thread)
                    .ok_or_else(|| fail(format!("{thread} has no project")))?;
                (thread, home)
            }
        };
        // Checked after the lookup on purpose, so a script learns whether
        // the id names a session before it learns it needs a terminal.
        if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
            return Err(fail(format!(
                "the TUI needs a terminal; use `bot ask -r {thread}` in scripts"
            )));
        }
        botd_tui::run_on(
            client,
            home,
            Some(thread),
            botd_tui::Setup::from_config(&config),
        )
        .await
        .map_err(|e| fail(format!("the terminal failed: {e}")))
    })
}

/// What `bot attach` was asked to open.
enum Target {
    Bot(String),
    Thread(String, Scope),
}

/// Which threads an id names first. A bot's standing thread is no session,
/// and its id, made when the server started, may begin as a session's does.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The threads of no bot, then any thread when none of them matches.
    Sessions,
    Threads,
}

impl Scope {
    fn admits(self, thread: &ThreadSummary) -> bool {
        self == Self::Threads || thread.bot.is_none()
    }

    const fn noun(self) -> &'static str {
        match self {
            Self::Sessions => "session",
            Self::Threads => "thread",
        }
    }
}

/// The root of the project the thread runs in, which the TUI takes as home.
pub(crate) fn home_of(shell: &ShellSnapshot, thread: ThreadId) -> Option<String> {
    shell
        .thread(thread)
        .and_then(|t| shell.project(t.project))
        .map(|p| p.root.clone())
}

/// The thread whose id is `wanted` or starts with it. Within `scope` first,
/// so a prefix a session and a standing thread share names the session, and
/// among all threads when the scope holds none, so a bot's standing thread
/// is still reached by its id.
pub(crate) fn find(shell: &ShellSnapshot, wanted: &str, scope: Scope) -> Result<ThreadId, Failed> {
    let within = |scope: Scope| -> Vec<ThreadId> {
        shell
            .threads
            .iter()
            .filter(|t| scope.admits(t))
            .map(|t| t.id)
            .filter(|id| id.to_string().starts_with(wanted))
            .collect()
    };
    let mut matching = within(scope);
    if matching.is_empty() {
        matching = within(Scope::Threads);
    }
    let noun = scope.noun();
    match matching.as_slice() {
        [one] => Ok(*one),
        [] => Err(fail(format!("no {noun} has the id {wanted}"))),
        _ => Err(fail(format!(
            "{wanted} names more than one {noun}; give more of the id"
        ))),
    }
}

/// Opens the TUI on the local server, starting one if none answers. It
/// opens on the standing thread of `[bots] default` when that bot exists, and
/// with the picker open otherwise.
pub fn tui(flags: &[String]) -> ExitCode {
    if !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
        return fail("the TUI needs a terminal; use `bot new` or `bot decide` in scripts").0;
    }
    // On another machine, this folder means nothing: the picker offers the
    // projects that daemon knows instead.
    let home = match remote_host() {
        Some(_) => String::new(),
        None => match project_folder(None) {
            Ok(home) => home.to_string_lossy().into_owned(),
            Err(e) => return fail(e).0,
        },
    };
    run_configured(flags, async move |client, _, config| {
        let setup = botd_tui::Setup::from_config(&config);
        let bot = match client.describe_server().await.map_err(fail)?.default_bot {
            Some(default) => {
                let shell = shell(&client).await?;
                crate::bots::standing(&shell, &default).ok()
            }
            None => None,
        };
        match bot {
            Some((thread, _)) => botd_tui::run_on(client, home, Some(thread), setup).await,
            None => botd_tui::run(client, home, setup).await,
        }
        .map_err(|e| fail(format!("the terminal failed: {e}")))
    })
}

/// The prompt from the arguments, or from standard input for `-` and, when
/// it is not a terminal, for no words. `None` when there is none.
pub(crate) fn prompt(words: &[String]) -> std::io::Result<Option<String>> {
    let from_input = match words {
        [] => !std::io::stdin().is_terminal(),
        [dash] => dash == "-",
        _ => false,
    };
    let text = if from_input {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        text
    } else {
        words.join(" ")
    };
    let text = text.trim();
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

pub(crate) fn project_folder(given: Option<&Path>) -> Result<PathBuf, String> {
    // This machine's folders mean nothing to a daemon on another one, so
    // the path is that machine's, passed as given.
    if let Some(host) = remote_host() {
        return match given {
            Some(path) if path.is_absolute() => Ok(path.to_owned()),
            _ => Err(format!(
                "on host `{host}`, name the project by its full path there, as `--project /path/on/{host}`"
            )),
        };
    }
    let start = match given {
        Some(path) => path.to_owned(),
        None => {
            std::env::current_dir().map_err(|e| format!("reading the current directory: {e}"))?
        }
    };
    let start = start
        .canonicalize()
        .map_err(|e| format!("{}: {e}", start.display()))?;
    if given.is_some() {
        return Ok(start);
    }
    Ok(botd_config::project_root(&start).unwrap_or(start))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[tokio::test]
    async fn a_command_with_no_answer_is_sent_again_under_its_id_and_then_reported() {
        let id = CommandId::from_u128(0xc1);
        let sent = Cell::new(0);
        let done = retried("sending", id, async || {
            sent.set(sent.get() + 1);
            if sent.get() < 3 {
                Err(CommandError::OutcomeUnknown)
            } else {
                Ok("stored")
            }
        })
        .await;
        assert!(matches!(done, Ok("stored")));
        assert_eq!(sent.get(), 3);

        // Still no answer after the last try: the person is told the id.
        let sent = Cell::new(0);
        let lost: Result<(), Failed> = retried("sending", id, async || {
            sent.set(sent.get() + 1);
            Err(CommandError::OutcomeUnknown)
        })
        .await;
        assert!(lost.is_err());
        assert_eq!(sent.get(), TRIES);

        // An answer that says no is not sent again.
        let sent = Cell::new(0);
        let refused: Result<(), Failed> = retried("sending", id, async || {
            sent.set(sent.get() + 1);
            Err(CommandError::Server {
                code: botd_client::protocol::ErrorCode::Malformed,
                message: "no".to_owned(),
            })
        })
        .await;
        assert!(refused.is_err());
        assert_eq!(sent.get(), 1);
    }
}
