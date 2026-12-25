//! `botd ask`, a quick question as a plain session, and `botd sessions`,
//! which finds any session again.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{IsTerminal, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use botd_client::domain::{
    GatedTool, HarnessContent, ItemContent, ItemId, ModelSelection, PermissionMode, ProfileId,
    RequestAnswer, RequestDetails, RequestId, ThreadCommand, ThreadId, ThreadOrigin, ToolKind,
    Tools, TurnId, TurnOutcome, UserMessage,
};
use botd_client::protocol::{
    ActivityAnswer, ActivityFilter, ActivityQuery, Role, ServerInfo, ShellSnapshot, ThreadSummary,
};
use botd_client::{Client, SyncState, command_id};
use botd_config::value::{AskIn, AskMode, Name};
use botd_config::{Config, XdgPaths, schema::PresetFile};
use botd_engine::presets::{self, Said};
use clap::{Args, ValueEnum};

use crate::decisions::{answer, approval_label};
use crate::log::plain;
use crate::session::{
    Failed, Scope, accepted, ensure_project, fail, find, new_id, project_folder, prompt,
    run_configured, session_started, shell,
};

#[derive(Args)]
pub struct Ask {
    /// Continue the newest session `botd ask` started.
    #[arg(long = "continue", conflicts_with = "resume")]
    last: bool,
    /// Continue any session: its id, or a unique prefix of it.
    #[arg(short = 'r', long, value_name = "ID", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    resume: Option<String>,
    /// What follows the first reply. Defaults to `[ask] mode`.
    #[arg(long, value_enum)]
    mode: Option<Mode>,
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
}

impl Ask {
    fn mode(&self, config: &Config) -> Mode {
        self.mode.unwrap_or(match config.ask.mode {
            AskMode::Once => Mode::Once,
            AskMode::Continue => Mode::Continue,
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
    /// The steps the preset holds, which a thread from it keeps.
    ask_before: Vec<GatedTool>,
}

pub fn ask(args: Ask, flags: &[String]) -> ExitCode {
    let question = match prompt(&args.question) {
        Ok(question) => question,
        Err(e) => return fail(format!("reading the question: {e}")).0,
    };
    run_configured(flags, async move |client, paths, config| {
        let mode = args.mode(&config);
        let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        if mode == Mode::Continue && !terminal {
            return Err(fail("`continue` needs a terminal; use `--mode once`"));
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
            Some(text) => send(&client, thread, text).await?,
            None => {
                return Err(fail(format!(
                    "ask a question; `botui attach --session {thread}` opens the session in the TUI"
                )));
            }
        };
        let requests = if mode == Mode::Once {
            Requests::Decline
        } else {
            Requests::Prompt
        };
        follow(&client, thread, turn, requests).await?;
        if mode == Mode::Continue {
            while let Some(text) = read_line("> ").await? {
                let turn = send(&client, thread, text).await?;
                follow(&client, thread, turn, requests).await?;
            }
        }
        eprintln!("session {thread}: `botd ask -r {thread}` continues it");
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
    let mut info = client.describe_server().await.map_err(fail)?;
    let in_project = here || config.ask.run_in == AskIn::Here;
    let root = if in_project {
        project_folder(None).map_err(fail)?
    } else {
        PathBuf::from(&info.asks)
    };
    if in_project {
        // A folder's settings may pick the profile an ask in it runs on.
        info = client
            .describe_server_for(Some(botd_client::domain::ProjectSelector::Path {
                path: root.to_string_lossy().into_owned(),
            }))
            .await
            .map_err(fail)?;
    }
    let mut settings = settings(config, paths, &info).map_err(fail)?;
    if here {
        settings.tools = settings.tools.with(ToolKind::Read);
    }
    let project = ensure_project(client, shell, &root).await?;
    let thread = ThreadId::from_uuid(new_id());
    let create = ThreadCommand::Create {
        spec: botd_client::domain::ThreadSpec {
            project,
            title: crate::session::title_from(question),
            profile: settings.profile,
            model: settings.model,
            permission_mode: settings.permission_mode,
            tools: settings.tools,
            origin: ThreadOrigin::Ask,
            ask_before: settings.ask_before,
            opened_by: None,
        },
    };
    session_started(
        paths,
        config,
        client.thread_command(thread, command_id(), create).await,
    )?;
    let first = presets::with_instructions(&settings.instructions, question);
    Ok((thread, Some(first)))
}

fn settings(config: &Config, paths: &XdgPaths, info: &ServerInfo) -> Result<Settings, String> {
    let ask = &config.ask;
    let said = match ask.preset.as_str() {
        "" => Said::from_keys(
            ask.model.as_ref(),
            ask.model_options.as_ref(),
            &ask.tools,
            &ask.instructions,
        ),
        name => Said::of(&PresetFile::read(&paths.preset_file(&Name::new(name)?))?),
    };
    let (profile, model) = said
        .model_or(info.defaults.profile.as_ref(), &info.defaults.model)
        .ok_or("the server has no profile to run a session on")?;
    Ok(Settings {
        profile,
        model,
        permission_mode: said
            .permission_mode
            .unwrap_or(info.defaults.permission_mode),
        tools: said.tools,
        instructions: said.instructions,
        ask_before: said.ask_before,
    })
}

fn newest_ask(shell: &ShellSnapshot) -> Result<ThreadId, Failed> {
    shell
        .threads
        .iter()
        .filter(|t| t.origin == ThreadOrigin::Ask)
        .max_by_key(|t| (t.last_activity_at, t.id))
        .map(|t| t.id)
        .ok_or_else(|| fail("`botd ask` has started no session yet"))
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
    eprintln!("botd ask: declined {}", summary(details));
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
                let ids: Vec<_> = options.iter().map(|o| plain(&o.id)).collect();
                format!("{}\n[{}] ", summary(details), ids.join("/"))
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
        } => {
            let label = approval_label(*action);
            let lines: Vec<_> = summary.lines().map(plain).collect();
            format!("{label} approval:\n  {}", lines.join("\n  "))
        }
        RequestDetails::Question { questions } => questions
            .iter()
            .map(|q| q.prompt.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn tool_line(content: &HarnessContent) -> String {
    match content {
        HarnessContent::Command { command } => format!("$ {}", plain(command)),
        HarnessContent::FileChange { files } => {
            let paths: Vec<_> = files.iter().map(|f| plain(&f.path)).collect();
            format!("file change: {}", paths.join(", "))
        }
        HarnessContent::Tool { name, .. } => plain(name),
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
    /// Print settings, adapter claims, active turn observations and approval controls as JSON.
    #[arg(long, value_name = "ID", value_parser = clap::builder::NonEmptyStringValueParser::new(), conflicts_with_all = ["asks", "project", "grep", "archived"])]
    inspect: Option<String>,
    /// Only sessions `botd ask` started.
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
    run_configured(flags, async move |client, _, _| {
        if client.role() == Role::Agent {
            return agent_sessions(&client, args).await;
        }
        let project = args
            .project
            .as_deref()
            .map(|p| project_folder(Some(p)))
            .transpose()
            .map_err(fail)?;
        if let Some(wanted) = &args.inspect {
            return inspect(&client, wanted).await;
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

/// The shell records thread settings. `DescribeServer` advertises what the
/// current adapter implements, even when no harness process is running.
async fn inspect(client: &Client, wanted: &str) -> Result<(), Failed> {
    use serde_json::json;

    // Both reads use the same connection and neither depends on the other.
    let (snapshot, info) = tokio::join!(shell(client), client.describe_server());
    let shell = snapshot?;
    let id = find(&shell, wanted, Scope::Sessions)?;
    let thread = shell
        .thread(id)
        .filter(|t| t.bot.is_none())
        .ok_or_else(|| fail(format!("no session has the id {wanted}")))?;
    let adapter = match info {
        Ok(info) => match info.profiles.iter().find(|p| p.profile == thread.profile) {
            Some(p) => json!({"advertised": p.capabilities}),
            None => json!({"unavailable": "the session profile is no longer registered"}),
        },
        Err(e) => describe_failure(&e),
    };
    let effective = match client.inspect_turn(id).await {
        Ok(botd_client::protocol::TurnInspection::Observed { turn, observation })
            if shell
                .decisions
                .iter()
                .all(|d| d.thread != id || d.turn == turn) =>
        {
            json!({"turn": turn, "observation": observation})
        }
        Ok(_) => {
            json!({"unavailable": "no current negotiation evidence"})
        }
        Err(_) => json!({"unavailable": "negotiation read failed"}),
    };
    let requests = shell
        .decisions
        .iter()
        .filter(|d| d.thread == id && matches!(d.details, RequestDetails::Approval { .. }))
        .map(|d| d.request)
        .collect::<Vec<_>>();
    let report = json!({
        "client": {"answer_approval": approval_command(client.role(), &requests)},
        "recorded": {
            "id": id,
            "profile": thread.profile,
            "model": thread.model,
            "permission_mode": thread.permission_mode,
            "tools": thread.tools,
        },
        "adapter": adapter,
        "effective": effective
    });
    println!("{report:#}");
    Ok(())
}

// Inspection reports may be shared. Keep the wire error code, never the
// server's free-form diagnostic, which can contain private configuration.
fn describe_failure(error: &botd_client::CommandError) -> serde_json::Value {
    use botd_client::CommandError;
    use serde_json::json;

    let reason = match error {
        CommandError::Server { code, .. } => json!(code),
        CommandError::NotConnected => json!("not_connected"),
        CommandError::OutcomeUnknown => json!("connection_lost"),
        CommandError::UnsupportedBatch => json!("unsupported"),
    };
    json!({"unavailable": format!("describe_server failed: {}", reason.as_str().unwrap_or("unknown"))})
}

fn approval_command(role: Role, requests: &[RequestId]) -> serde_json::Value {
    use serde_json::json;

    if role != Role::Operator {
        json!({"unavailable": "only an operator can answer approvals"})
    } else if requests.is_empty() {
        json!({"unavailable": "no pending harness approval"})
    } else {
        json!({"command": "botd decide <request> <answer>", "requests": requests})
    }
}

/// `botd sessions` from a bot's agent, which lists every session it may see:
/// a filter is the person's, and the server filters nothing.
async fn agent_sessions(client: &Client, args: &Sessions) -> Result<(), Failed> {
    if args.inspect.is_some()
        || args.asks
        || args.project.is_some()
        || args.grep.is_some()
        || args.archived
    {
        return Err(fail(
            "an agent lists every session it may see, and takes only `--json` of the options",
        ));
    }
    crate::agent_session::list(client, args.json).await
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_keeps_only_the_server_error_code() {
        let report = describe_failure(&botd_client::CommandError::Server {
            code: botd_client::protocol::ErrorCode::UnknownMethod,
            message: "private fixture detail".into(),
        });
        assert_eq!(
            report,
            serde_json::json!({"unavailable": "describe_server failed: unknown_method"})
        );
    }

    #[test]
    fn an_edit_preview_preserves_case_and_does_not_claim_success() {
        use botd_client::domain::{ApprovalAction, FileChange, FileChangeKind};

        let details = RequestDetails::Approval {
            action: ApprovalAction::FileChange,
            summary: "edit CaseFile.txt\n@@\n- ValueABC\n+ ValueXYZ\u{1b}[31m\n[cut]".into(),
            options: vec![],
        };
        let shown = summary(&details);
        assert!(shown.contains("CaseFile.txt"));
        assert!(shown.contains("\n  - ValueABC\n  + ValueXYZ"));
        assert!(shown.ends_with("\n  [cut]"));
        assert!(!shown.contains('\u{1b}'));
        let item = HarnessContent::FileChange {
            files: vec![FileChange {
                path: "CaseFile.txt\r".into(),
                change: FileChangeKind::Modify,
            }],
        };
        assert_eq!(tool_line(&item), "file change: CaseFile.txt ");
    }

    #[test]
    fn only_operators_get_approval_commands() {
        let requests = [RequestId::from_u128(1)];
        for role in [Role::Observer, Role::Agent, Role::Unknown] {
            let answer = approval_command(role, &requests);
            assert!(answer.get("command").is_none());
            assert!(answer.get("requests").is_none());
            assert!(answer["unavailable"].as_str().unwrap().contains("operator"));
        }
    }
}
