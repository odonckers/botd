//! `bot ask`, a quick question as a plain session, and `bot sessions`,
//! which finds any session again.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{IsTerminal, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use botd_client::domain::{
    HarnessContent, ItemContent, ItemId, ModelId, ModelSelection, PermissionMode, ProfileId,
    RequestAnswer, RequestDetails, RequestId, SessionCall, SessionOutcome, ThreadCommand, ThreadId,
    ThreadOrigin, ToolKind, Tools, TurnId, TurnOutcome, UserMessage,
};
use botd_client::protocol::{
    ActivityAnswer, ActivityFilter, ActivityQuery, Role, ServerInfo, ShellSnapshot, ThreadSummary,
};
use botd_client::{Client, CommandError, SyncState, command_id};
use botd_config::value::{self as cv, AskIn, AskMode, Name, ToolClass};
use botd_config::{Config, XdgPaths, schema::PresetFile};
use clap::{Args, ValueEnum};

use crate::decisions::answer;
use crate::log::plain;
use crate::session::{
    Failed, Scope, accepted, ensure_project, fail, find, new_id, project_folder, prompt,
    run_configured, shell,
};

#[derive(Args)]
pub struct Ask {
    /// Continue the newest session `bot ask` started.
    #[arg(long = "continue", conflicts_with = "resume")]
    last: bool,
    /// Continue any session: its id, or a unique prefix of it.
    #[arg(short = 'r', long, value_name = "ID")]
    resume: Option<String>,
    /// What follows the first reply. Defaults to `[ask] mode`.
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// Open the session in the TUI. Short for `--mode tui`.
    #[arg(short = 'i', conflicts_with = "mode")]
    tui: bool,
    /// Ask in the project around the current directory, and let the agent
    /// read files there.
    #[arg(long)]
    here: bool,
    /// The question. Read from standard input when it is not a terminal
    /// and no words are given.
    question: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Mode {
    /// Print the reply and exit.
    Once,
    /// Wait in the terminal for the next question.
    Continue,
    /// Open the session in the TUI.
    Tui,
}

impl Ask {
    fn mode(&self, config: &Config) -> Mode {
        if self.tui {
            return Mode::Tui;
        }
        self.mode.unwrap_or(match config.ask.mode {
            AskMode::Once => Mode::Once,
            AskMode::Continue => Mode::Continue,
            AskMode::Tui => Mode::Tui,
        })
    }
}

/// The settings a new ask starts with, from `[ask]` or its preset.
struct Settings {
    profile: ProfileId,
    model: ModelSelection,
    permission_mode: PermissionMode,
    tools: Tools,
    instructions: String,
}

pub fn ask(args: Ask, flags: &[String]) -> ExitCode {
    let question = match prompt(&args.question) {
        Ok(question) => question,
        Err(e) => return fail(format!("reading the question: {e}")).0,
    };
    run_configured(flags, async move |client, paths, config| {
        let mode = args.mode(&config);
        let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        if matches!(mode, Mode::Tui | Mode::Continue) && !terminal {
            return Err(fail(
                "`tui` and `continue` need a terminal; use `--mode once`",
            ));
        }
        let shell = shell(&client).await?;
        let resumed = if let Some(wanted) = &args.resume {
            Some(find(&shell, wanted, Scope::Sessions)?)
        } else if args.last {
            Some(newest_ask(&shell)?)
        } else {
            None
        };
        let (thread, first) = if let Some(thread) = resumed {
            (thread, question)
        } else {
            let question = question.ok_or_else(|| fail("ask a question"))?;
            start(&client, &shell, &paths, &config, args.here, &question).await?
        };
        let turn = match first {
            Some(text) => Some(send(&client, thread, text).await?),
            None if mode == Mode::Tui => None,
            None => return Err(fail("ask a question, or add `-i` to open the session")),
        };
        if mode == Mode::Tui {
            let home = project_folder(None).map_err(fail)?;
            let look = botd_tui::Look::from_env(config.tui.border, config.tui.panes);
            return botd_tui::run_on(
                client,
                home.to_string_lossy().into_owned(),
                Some(thread),
                look,
            )
            .await
            .map_err(|e| fail(format!("the terminal failed: {e}")));
        }
        let requests = if mode == Mode::Once {
            Requests::Decline
        } else {
            Requests::Prompt
        };
        if let Some(turn) = turn {
            follow(&client, thread, turn, requests).await?;
        }
        if mode == Mode::Continue {
            while let Some(text) = read_line("> ").await? {
                let turn = send(&client, thread, text).await?;
                follow(&client, thread, turn, requests).await?;
            }
        }
        eprintln!("session {thread}: `bot ask -r {thread}` continues it");
        Ok(())
    })
}

/// Starts a new ask and returns its thread and first message: the
/// instructions, then the question.
async fn start(
    client: &Client,
    shell: &ShellSnapshot,
    paths: &XdgPaths,
    config: &Config,
    here: bool,
    question: &str,
) -> Result<(ThreadId, Option<String>), Failed> {
    let info = client.describe_server().await.map_err(fail)?;
    let mut settings = settings(config, paths, &info).map_err(fail)?;
    let root = if here || config.ask.run_in == AskIn::Here {
        project_folder(None).map_err(fail)?
    } else {
        PathBuf::from(&info.asks)
    };
    if here {
        settings.tools = settings.tools.with(ToolKind::Read);
    }
    let project = ensure_project(client, shell, &root).await?;
    let thread = ThreadId::from_uuid(new_id());
    let create = ThreadCommand::Create {
        spec: botd_client::domain::ThreadSpec {
            project,
            title: botd_tui::title_from(question),
            profile: settings.profile,
            model: settings.model,
            permission_mode: settings.permission_mode,
            tools: settings.tools,
            origin: ThreadOrigin::Ask,
            ask_before: Vec::new(),
        },
    };
    accepted(
        "starting the session",
        client.thread_command(thread, command_id(), create).await,
    )?;
    let first = if settings.instructions.trim().is_empty() {
        question.to_owned()
    } else {
        format!("{}\n\n{question}", settings.instructions.trim())
    };
    Ok((thread, Some(first)))
}

fn settings(config: &Config, paths: &XdgPaths, info: &ServerInfo) -> Result<Settings, String> {
    let ask = &config.ask;
    let preset = match ask.preset.as_str() {
        "" => None,
        name => {
            let name = Name::new(name)?;
            let path = paths.preset_file(&name);
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("reading the preset {}: {e}", path.display()))?;
            let preset = PresetFile::parse(&path, &text).map_err(|problems| {
                let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
                problems.join("\n")
            })?;
            Some(preset)
        }
    };
    let (model_ref, options, tools, instructions) = match &preset {
        Some(p) => (&p.model, &p.model_options, &p.tools, &p.instructions),
        None => (
            &ask.model,
            &ask.model_options,
            &ask.tools,
            &ask.instructions,
        ),
    };
    let (profile, model) = match model_ref.as_ref().and_then(cv::ModelRef::parts) {
        Some((instance, model)) => (ProfileId(instance.to_owned()), ModelId(model.to_owned())),
        None => (
            info.defaults
                .profile
                .clone()
                .ok_or("the server has no profile to run a session on")?,
            info.defaults.model.model.clone(),
        ),
    };
    let options = options.as_ref().map_or_else(
        || info.defaults.model.options.clone(),
        |o| o.0.iter().map(|(k, v)| (k.clone(), option(v))).collect(),
    );
    let permission_mode = preset
        .as_ref()
        .and_then(|p| p.permission_mode)
        .map_or(info.defaults.permission_mode, permission_mode);
    Ok(Settings {
        profile,
        model: ModelSelection { model, options },
        permission_mode,
        tools: tools.iter().map(|t| tool_kind(*t)).collect(),
        instructions: instructions.clone(),
    })
}

fn option(value: &cv::OptionValue) -> String {
    match value {
        cv::OptionValue::Str(s) => s.clone(),
        cv::OptionValue::Bool(b) => b.to_string(),
        cv::OptionValue::Int(n) => n.to_string(),
        cv::OptionValue::Float(x) => x.to_string(),
    }
}

const fn permission_mode(mode: cv::PermissionMode) -> PermissionMode {
    match mode {
        cv::PermissionMode::ApprovalRequired => PermissionMode::ApprovalRequired,
        cv::PermissionMode::AutoAcceptEdits => PermissionMode::AutoAcceptEdits,
        cv::PermissionMode::Auto => PermissionMode::Auto,
        cv::PermissionMode::FullAccess => PermissionMode::FullAccess,
    }
}

const fn tool_kind(class: ToolClass) -> ToolKind {
    match class {
        ToolClass::Web => ToolKind::Web,
        ToolClass::Read => ToolKind::Read,
        ToolClass::Edit => ToolKind::Edit,
        ToolClass::Shell => ToolKind::Shell,
    }
}

fn newest_ask(shell: &ShellSnapshot) -> Result<ThreadId, Failed> {
    shell
        .threads
        .iter()
        .filter(|t| t.origin == ThreadOrigin::Ask)
        .max_by_key(|t| (t.last_activity_at, t.id))
        .map(|t| t.id)
        .ok_or_else(|| fail("`bot ask` has started no session yet"))
}

async fn send(client: &Client, thread: ThreadId, text: String) -> Result<TurnId, Failed> {
    let turn = TurnId::from_uuid(new_id());
    let send = ThreadCommand::SendMessage {
        turn,
        item: ItemId::from_uuid(new_id()),
        message: UserMessage {
            text,
            attachments: Vec::new(),
        },
    };
    accepted(
        "sending the question",
        client.thread_command(thread, command_id(), send).await,
    )?;
    Ok(turn)
}

/// What to do with a harness's approval or question.
#[derive(Clone, Copy)]
enum Requests {
    /// Decline it, as nobody is there to answer.
    Decline,
    /// Ask in the terminal.
    Prompt,
}

/// What the reply printer still has to do once the view is released.
enum Pending {
    Request(RequestId, RequestDetails),
    Settled(Option<TurnOutcome>),
}

/// Prints the reply to `turn` until it settles. On a terminal the text
/// streams as it arrives; otherwise only the finished reply is printed.
/// Tool calls go to standard error.
async fn follow(
    client: &Client,
    thread: ThreadId,
    turn: TurnId,
    requests: Requests,
) -> Result<(), Failed> {
    let streaming = std::io::stdout().is_terminal();
    let mut sub = client.subscribe_thread(thread);
    let mut out = Printer::default();
    let mut tools_shown: BTreeSet<ItemId> = BTreeSet::new();
    let mut handled: BTreeSet<RequestId> = BTreeSet::new();
    loop {
        let mut pending = Vec::new();
        {
            let view = sub.view();
            if let SyncState::Failed(e) = &view.sync {
                return Err(fail(e));
            }
            let t = view.mirror.as_ref().and_then(|m| m.stream.thread());
            if let (Some(mirror), Some(t), Some(this)) =
                (view.mirror.as_ref(), t, t.and_then(|t| t.turn(turn)))
            {
                for item in t.items().iter().filter(|i| i.turn() == turn) {
                    let ItemContent::Harness(content) = item.content() else {
                        continue;
                    };
                    match content {
                        HarnessContent::AssistantMessage { text } if streaming => {
                            out.show(item.id(), text);
                        }
                        HarnessContent::AssistantMessage { .. }
                        | HarnessContent::Reasoning { .. }
                        | HarnessContent::Plan { .. } => {}
                        other => {
                            if tools_shown.insert(item.id()) {
                                eprintln!("· {}", tool_line(other));
                            }
                        }
                    }
                }
                if streaming {
                    for s in mirror.streaming.iter().filter(|s| {
                        s.turn == turn
                            && s.channel == botd_client::domain::DeltaChannel::AssistantText
                    }) {
                        out.show(s.item, &s.text);
                    }
                }
                for request in t.requests().iter().filter(|r| r.turn() == turn) {
                    if request.is_open() && handled.insert(request.id()) {
                        pending.push(Pending::Request(request.id(), request.details().clone()));
                    }
                }
                if this.phase().is_terminal() {
                    if !streaming {
                        for item in t.items().iter().filter(|i| i.turn() == turn) {
                            if let ItemContent::Harness(HarnessContent::AssistantMessage { text }) =
                                item.content()
                            {
                                out.show(item.id(), text);
                            }
                        }
                    }
                    pending.push(Pending::Settled(this.outcome().cloned()));
                }
            }
        }
        for step in pending {
            match step {
                Pending::Request(request, details) => {
                    let command = match requests {
                        Requests::Decline => decline(turn, request, &details),
                        Requests::Prompt => ThreadCommand::AnswerRequest {
                            request,
                            answer: ask_in_terminal(&details).await?,
                        },
                    };
                    accepted(
                        "answering",
                        client.thread_command(thread, command_id(), command).await,
                    )?;
                }
                Pending::Settled(outcome) => {
                    out.end();
                    return match outcome {
                        Some(TurnOutcome::Completed) => Ok(()),
                        Some(TurnOutcome::Failed { message }) => {
                            Err(fail(format!("the turn failed: {message}")))
                        }
                        Some(TurnOutcome::Interrupted) => Err(fail("the turn was interrupted")),
                        None => Err(fail("the turn was cancelled")),
                    };
                }
            }
        }
        if sub.changed().await.is_err() {
            return Err(fail("the connection closed"));
        }
    }
}

/// Declines an approval with its `deny` option, or interrupts the turn
/// when it has none, as with a question. Either way the agent is told.
fn decline(turn: TurnId, request: RequestId, details: &RequestDetails) -> ThreadCommand {
    eprintln!("bot ask: declined {}", summary(details));
    match details {
        RequestDetails::Approval { options, .. } if options.iter().any(|o| o.id == "deny") => {
            ThreadCommand::AnswerRequest {
                request,
                answer: RequestAnswer::Choose {
                    option: "deny".to_owned(),
                },
            }
        }
        _ => ThreadCommand::Interrupt { turn },
    }
}

async fn ask_in_terminal(details: &RequestDetails) -> Result<RequestAnswer, Failed> {
    loop {
        let question = match details {
            RequestDetails::Approval { options, .. } => {
                let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
                format!("{} [{}] ", summary(details), ids.join("/"))
            }
            RequestDetails::Question { .. } => format!("{} ", summary(details)),
        };
        let Some(line) = read_line(&question).await? else {
            return Err(fail("no answer was given"));
        };
        match answer(details, &line, &[]) {
            Ok(answer) => return Ok(answer),
            Err(e) => eprintln!("{e}"),
        }
    }
}

fn summary(details: &RequestDetails) -> String {
    match details {
        RequestDetails::Approval {
            action, summary, ..
        } => format!("{action:?}: {summary}").to_lowercase(),
        RequestDetails::Question { questions } => questions
            .iter()
            .map(|q| q.prompt.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn tool_line(content: &HarnessContent) -> String {
    match content {
        HarnessContent::Command { command } => format!("$ {command}"),
        HarnessContent::FileChange { files } => {
            let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
            format!("changed {}", paths.join(", "))
        }
        HarnessContent::Tool { name, .. } => name.clone(),
        HarnessContent::AssistantMessage { .. }
        | HarnessContent::Reasoning { .. }
        | HarnessContent::Plan { .. } => String::new(),
    }
}

/// One line from the terminal, after `prompt` on standard error. `None`
/// at the end of input or on an empty line.
async fn read_line(prompt: &str) -> Result<Option<String>, Failed> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let line = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|n| (n, line))
    })
    .await
    .map_err(|e| fail(format!("reading the terminal: {e}")))?
    .map_err(|e| fail(format!("reading the terminal: {e}")))?;
    let (read, line) = line;
    let line = line.trim();
    Ok((read > 0 && !line.is_empty()).then(|| line.to_owned()))
}

/// Writes each reply item's text once, printing only what is new since the
/// last call, with a blank line between items.
#[derive(Default)]
struct Printer {
    shown: BTreeMap<ItemId, usize>,
    last: Option<ItemId>,
    ends_with_newline: bool,
}

impl Printer {
    fn show(&mut self, item: ItemId, text: &str) {
        let done = self.shown.get(&item).copied().unwrap_or(0);
        let Some(new) = text.get(done..).filter(|n| !n.is_empty()) else {
            return;
        };
        let mut stdout = std::io::stdout().lock();
        if self.last.is_some_and(|last| last != item) {
            let blank = if self.ends_with_newline { "" } else { "\n" };
            let _ = writeln!(stdout, "{blank}");
        }
        let _ = write!(stdout, "{new}");
        let _ = stdout.flush();
        self.shown.insert(item, text.len());
        self.last = Some(item);
        self.ends_with_newline = new.ends_with('\n');
    }

    fn end(&self) {
        if self.last.is_some() && !self.ends_with_newline {
            println!();
        }
    }
}

#[derive(Args)]
pub struct Sessions {
    /// Only sessions `bot ask` started.
    #[arg(long)]
    asks: bool,
    /// Only sessions in this project folder.
    #[arg(long, value_name = "DIR")]
    project: Option<PathBuf>,
    /// Only sessions where this text was said, in a prompt or a reply,
    /// ignoring case. Searches the activity log.
    #[arg(long, value_name = "TEXT")]
    grep: Option<String>,
    /// Include archived sessions.
    #[arg(long)]
    archived: bool,
    /// Print JSON, for scripts.
    #[arg(long)]
    json: bool,
}

pub fn sessions(args: &Sessions, flags: &[String]) -> ExitCode {
    let project = match args.project.as_deref().map(|p| project_folder(Some(p))) {
        None => None,
        Some(Ok(root)) => Some(root),
        Some(Err(e)) => return fail(e).0,
    };
    run_configured(flags, async move |client, _, _| {
        if client.role() == Role::Agent {
            return agent_sessions(&client, args).await;
        }
        let shell = shell(&client).await?;
        let project = match &project {
            None => None,
            Some(root) => Some(
                shell
                    .projects
                    .iter()
                    .find(|p| std::path::Path::new(&p.root) == root)
                    .map(|p| p.id)
                    .ok_or_else(|| fail(format!("no session is in {}", root.display())))?,
            ),
        };
        let said = match &args.grep {
            Some(text) => Some(sessions_saying(&client, text).await?),
            None => None,
        };
        let mut threads: Vec<&ThreadSummary> = shell
            .threads
            .iter()
            .filter(|t| t.bot.is_none())
            .filter(|t| said.as_ref().is_none_or(|s| s.contains(&t.id.to_string())))
            .filter(|t| args.archived || !t.archived)
            .filter(|t| !args.asks || t.origin == ThreadOrigin::Ask)
            .filter(|t| project.is_none_or(|p| t.project == p))
            .collect();
        threads.sort_by_key(|t| std::cmp::Reverse((t.last_activity_at, t.id)));
        if args.json {
            let json = serde_json::to_string_pretty(&threads)
                .map_err(|e| fail(format!("writing JSON: {e}")))?;
            println!("{json}");
            return Ok(());
        }
        if threads.is_empty() {
            eprintln!("no sessions");
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        for t in threads {
            let project = plain(shell.project(t.project).map_or("?", |p| p.title.as_str()));
            let origin = match t.origin {
                ThreadOrigin::Session => "session",
                ThreadOrigin::Ask => "ask",
            };
            println!(
                "{}  {:>4}  {origin:<7}  {project}  {}",
                t.id,
                crate::time::age(now - t.last_activity_at.0),
                plain(&t.title)
            );
        }
        Ok(())
    })
}

/// `bot sessions` from a bot's agent: the server lists the plain sessions
/// the bot's `sessions` lets it see, which are all of them or none. A filter
/// is the person's: the server filters nothing.
async fn agent_sessions(client: &Client, args: &Sessions) -> Result<(), Failed> {
    if args.asks || args.project.is_some() || args.grep.is_some() || args.archived {
        return Err(fail(
            "an agent lists every session it may see, and takes only `--json` of the options",
        ));
    }
    let sessions = match client.sessions(SessionCall::List).await {
        Ok(SessionOutcome::Listed { sessions }) => sessions,
        Ok(_) => return Err(fail("the server answered with something else than a list")),
        Err(CommandError::Server { message, .. }) => return Err(fail(message)),
        Err(e) => return Err(fail(e)),
    };
    if args.json {
        let json = serde_json::to_string_pretty(&sessions)
            .map_err(|e| fail(format!("writing JSON: {e}")))?;
        println!("{json}");
        return Ok(());
    }
    if sessions.is_empty() {
        eprintln!("no sessions");
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    for s in sessions {
        println!(
            "{}  {:>4}  {}  {}",
            s.id,
            crate::time::age(now - s.last_activity_at.0),
            plain(&s.project),
            plain(&s.title)
        );
    }
    Ok(())
}

/// The sessions with a prompt or a reply in the activity log whose summary
/// or body holds `text`, read a page at a time to the end.
async fn sessions_saying(client: &Client, text: &str) -> Result<BTreeSet<String>, Failed> {
    let mut found = BTreeSet::new();
    let mut after = None;
    loop {
        let filter = ActivityFilter {
            grep: Some(text.to_owned()),
            kind: vec!["prompt.*".to_owned(), "reply.*".to_owned()],
            limit: Some(1000),
            after,
            ..ActivityFilter::default()
        };
        match crate::log::ask(client, ActivityQuery::Filter(Box::new(filter))).await? {
            ActivityAnswer::Rows { rows, next } => {
                found.extend(rows.into_iter().filter_map(|row| row.session));
                match next {
                    Some(cursor) => after = Some(cursor),
                    None => return Ok(found),
                }
            }
            other => return Err(fail(format!("the server answered with {other:?}"))),
        }
    }
}
