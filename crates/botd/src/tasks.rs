//! `botd run`, `botd tasks` and `botd task`: handing a bot work and following it.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

use botd_client::domain::{BotCommand, BotName, OrderKind, TaskId, TaskLink, ThreadId};
use botd_client::protocol::{
    JournalKind, ProjectSelector, ShellSnapshot, TaskDetail, TaskResult, TaskSummary, ThreadSummary,
};
use botd_client::{Client, NewTask, SyncState, command_id};
use clap::Args;

use crate::decisions::waiting_on;
use crate::log::plain;
use crate::session::{self, Failed, accepted, fail, management, project_folder, run};
use crate::time::utc;

#[derive(Args)]
pub struct Run {
    /// The bot to hand the work to. Defaults to the bot `[bots] default`
    /// names.
    #[arg(long, value_name = "NAME")]
    bot: Option<String>,
    /// Where the work happens: the title of a project, or a path to a
    /// folder. A value with a `/` in it, or that starts with `.` or `~`, is
    /// a path. Defaults to the project around the current directory.
    #[arg(long, value_name = "NAME OR PATH")]
    project: Option<String>,
    /// A line to show for the task. Defaults to the first line of the
    /// prompt.
    #[arg(long)]
    title: Option<String>,
    /// Stay attached, print each status line the bot reports, then the
    /// outcome. The exit status is 0 when the task is done.
    #[arg(long)]
    wait: bool,
    /// A task of the same bot this one starts after: it gets no worker until
    /// that task is done. Give it more than once for more tasks.
    #[arg(long, value_name = "TASK")]
    after: Vec<String>,
    /// A task of the same bot this one finishes after: it is worked on at
    /// once, and reported done only once that task is done.
    #[arg(long, value_name = "TASK")]
    finish_after: Vec<String>,
    /// The work, in your own words. `-`, or nothing on a command line whose
    /// input is not a terminal, reads it from standard input.
    prompt: Vec<String>,
}

#[derive(Args)]
pub struct Tasks {
    /// Show finished tasks too.
    #[arg(long)]
    all: bool,
    /// Show only tasks whose title contains this literal text, ignoring case.
    #[arg(long, value_name = "TEXT", value_parser = title_filter)]
    title: Option<String>,
    /// Show only this bot's tasks.
    #[arg(long, value_name = "NAME")]
    bot: Option<String>,
    /// Print JSON, for scripts.
    #[arg(long)]
    json: bool,
}

fn title_filter(text: &str) -> Result<String, &'static str> {
    if text.trim().is_empty() {
        return Err("give a non-blank part of the task title");
    }
    Ok(text.to_lowercase())
}

#[derive(Args)]
pub struct Task {
    /// The task: its id, or a unique prefix of it.
    id: String,
    /// Cancel the task, and the subtasks under it.
    #[arg(long, conflicts_with_all = ["after", "finish_after", "not_after"])]
    cancel: bool,
    /// Make the task start after this task of the same bot.
    #[arg(long, value_name = "TASK", conflicts_with_all = ["finish_after", "not_after"])]
    after: Option<String>,
    /// Make the task finish after this task of the same bot.
    #[arg(long, value_name = "TASK", conflicts_with = "not_after")]
    finish_after: Option<String>,
    /// Take away the link that makes the task come after this one.
    #[arg(long, value_name = "TASK")]
    not_after: Option<String>,
    /// Print JSON, for scripts.
    #[arg(long, conflicts_with_all = ["cancel", "after", "finish_after", "not_after"])]
    json: bool,
}

/// `botd run`: files the work with a bot and prints the task's id.
pub fn hand_over(args: Run, flags: &[String]) -> ExitCode {
    let prompt = match session::prompt(&args.prompt) {
        Ok(Some(prompt)) => prompt,
        Ok(None) => return fail("no prompt: give the work as words or on standard input").0,
        Err(e) => return fail(format!("reading the prompt: {e}")).0,
    };
    let bot = match args.bot.as_deref().map(BotName::new).transpose() {
        Ok(bot) => bot,
        Err(e) => return fail(format!("the bot's name: {e}")).0,
    };
    let project = match selector(args.project.as_deref()) {
        Ok(project) => project,
        Err(e) => return fail(e).0,
    };
    run(flags, async move |client| {
        let mut after = Vec::new();
        if !args.after.is_empty() || !args.finish_after.is_empty() {
            let shell = management(&client).await?;
            for (named, kind) in args.after.iter().map(|n| (n, OrderKind::StartAfter)).chain(
                args.finish_after
                    .iter()
                    .map(|n| (n, OrderKind::FinishAfter)),
            ) {
                after.push(TaskLink {
                    task: find(&shell, named)?.id,
                    kind,
                });
            }
        }
        let new = NewTask {
            after,
            prompt,
            bot,
            project: Some(project),
            title: args.title,
        };
        let (task, owner) = client.submit_task(command_id(), new).await.map_err(fail)?;
        println!("{task}");
        let shell = management(&client).await?;
        let name = shell.bot(owner).map_or("the bot", |b| b.name.as_str());
        eprintln!("{name} took the task");
        if args.wait {
            follow(&client, task).await?;
        }
        Ok(())
    })
}

/// Whether `--project` names a path rather than a project.
fn is_path(value: &str) -> bool {
    value.contains('/') || value.starts_with('.') || value.starts_with('~')
}

/// The project a task runs in: the one `--project` names, or the one around
/// the current directory.
pub(crate) fn selector(given: Option<&str>) -> Result<ProjectSelector, String> {
    let Some(value) = given else {
        return folder(None);
    };
    if !is_path(value) {
        return Ok(ProjectSelector::Name {
            name: value.to_owned(),
        });
    }
    let expanded = match value.strip_prefix('~') {
        None => value.to_owned(),
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            let home = std::env::var_os("HOME").ok_or("HOME is not set, so `~` names nothing")?;
            format!("{}{rest}", home.to_string_lossy())
        }
        Some(_) => return Err(format!("{value}: only `~` and `~/…` are understood")),
    };
    folder(Some(Path::new(&expanded)))
}

fn folder(given: Option<&Path>) -> Result<ProjectSelector, String> {
    let root = project_folder(given)?;
    Ok(ProjectSelector::Path {
        path: root.to_string_lossy().into_owned(),
    })
}

/// Prints each status line as the bot reports it and each decision the
/// task waits on, then the outcome. Ends `Ok` when the task is done.
///
/// A status line goes to standard output. A decision is for you rather than
/// for a script's data, and goes to standard error.
async fn follow(client: &Client, task: TaskId) -> Result<(), Failed> {
    let mut shell = client.subscribe_management();
    let mut seen: Option<TaskSummary> = None;
    let mut printed = 0;
    let mut announced = BTreeSet::new();
    loop {
        let (now, waiting) = {
            let view = shell.view();
            match (&view.sync, &view.mirror) {
                (SyncState::Failed(e), _) => return Err(fail(e)),
                (_, Some(mirror)) => {
                    let now = mirror.shell.task(task).cloned();
                    let waiting = now
                        .as_ref()
                        .map(|t| waiting_on(&mirror.shell, t))
                        .unwrap_or_default();
                    (now, waiting)
                }
                _ => (None, Vec::new()),
            }
        };
        // Any change to the summary may be a line to print, and a bot that
        // says the same thing twice moves `updated_at` each time.
        if now.is_some() && now != seen {
            let detail = client.read_task(task).await.map_err(fail)?;
            for entry in detail.journal.iter().skip(printed) {
                if entry.kind == JournalKind::Status {
                    println!("{}", plain(&entry.line));
                }
            }
            printed = detail.journal.len();
            let mut asked = false;
            for (id, line) in waiting {
                if announced.insert(id) {
                    eprintln!("waiting on you: {line}");
                    asked = true;
                }
            }
            if !asked
                && now.as_ref().is_some_and(|n| n.needs_user)
                && seen.as_ref().is_none_or(|s| !s.needs_user)
            {
                eprintln!("the task is waiting on you; `botd decide` lists what");
            }
            if let Some(outcome) = &detail.outcome {
                return outcome_of(outcome);
            }
            seen = now;
        }
        shell
            .changed()
            .await
            .map_err(|_| fail("the connection closed"))?;
    }
}

/// `Ok` for a task that is done, which prints its summary.
fn outcome_of(outcome: &TaskResult) -> Result<(), Failed> {
    match outcome {
        TaskResult::Done { summary } => {
            for line in summary.lines() {
                println!("{}", plain(line));
            }
            Ok(())
        }
        TaskResult::Failed { reason } => Err(fail(format!("the task failed: {}", plain(reason)))),
        TaskResult::Cancelled => Err(fail("the task was cancelled")),
    }
}

/// `botd tasks`: the tasks as a tree.
pub fn list(args: &Tasks, flags: &[String]) -> ExitCode {
    run(flags, async move |client| {
        let shell = management(&client).await?;
        let wanted = match args.bot.as_deref() {
            Some(name) => Some(
                shell
                    .bots
                    .iter()
                    .find(|b| b.name == name)
                    .map(|b| b.id)
                    .ok_or_else(|| fail(format!("no bot is called {name}")))?,
            ),
            None => None,
        };
        let shown: Vec<&TaskSummary> = shell
            .tasks
            .iter()
            .filter(|t| args.all || t.phase.is_open())
            .filter(|t| wanted.is_none_or(|bot| t.bot == bot))
            .filter(|t| {
                args.title
                    .as_ref()
                    .is_none_or(|title| t.title.to_lowercase().contains(title))
            })
            .collect();
        if args.json {
            let json = serde_json::to_string_pretty(&shown)
                .map_err(|e| fail(format!("writing JSON: {e}")))?;
            println!("{json}");
            return Ok(());
        }
        if shown.is_empty() {
            if args.title.is_some() {
                eprintln!("no matching tasks");
            } else {
                eprintln!("no tasks; hand a bot work with `botd run`");
            }
        }
        for line in render(&shell, &shown) {
            println!("{line}");
        }
        Ok(())
    })
}

/// `items` in depth-first order with each one's depth: a parent, then its
/// children in the order of `items`. An item whose parent is not among
/// `items` is a root.
fn tree<T: Copy, K: Copy + PartialEq>(
    items: &[T],
    id: impl Fn(T) -> K,
    parent: impl Fn(T) -> Option<K>,
) -> Vec<(usize, T)> {
    let children = |of: K, depth: usize| -> Vec<(usize, T)> {
        let found = items.iter().copied().filter(|t| parent(*t) == Some(of));
        found.map(|t| (depth, t)).collect()
    };
    let mut stack: Vec<(usize, T)> = items
        .iter()
        .copied()
        .filter(|t| parent(*t).is_none_or(|p| !items.iter().any(|o| id(*o) == p)))
        .map(|t| (0, t))
        .rev()
        .collect();
    let mut walked = Vec::new();
    while let Some((depth, item)) = stack.pop() {
        walked.push((depth, item));
        stack.extend(children(id(item), depth + 1).into_iter().rev());
    }
    walked
}

/// The tasks as lines of a tree, oldest first, each task's subtasks under it.
fn render(shell: &ShellSnapshot, tasks: &[&TaskSummary]) -> Vec<String> {
    let mut oldest = tasks.to_vec();
    oldest.sort_by_key(|t| t.created_at);
    let bot_width = tasks
        .iter()
        .map(|t| bot_name(shell, t).chars().count())
        .max()
        .unwrap_or(0);
    tree(&oldest, |t| t.id, |t| t.parent)
        .into_iter()
        .map(|(depth, task)| {
            let mut line = format!(
                "{}{}  {:<9}  {:<bot_width$}  {}",
                "  ".repeat(depth),
                task_id(shell, task.id),
                task.phase.name(),
                bot_name(shell, task),
                plain(&task.title),
            );
            if let Some(doing) = task.doing.as_deref().filter(|_| task.phase.is_open()) {
                line.push_str("  - ");
                line.push_str(&plain(doing));
            }
            if task.needs_user {
                line.push_str("  (waiting on you)");
            }
            line
        })
        .collect()
}

fn bot_name<'a>(shell: &'a ShellSnapshot, task: &TaskSummary) -> &'a str {
    shell.bot(task.bot).map_or("?", |b| b.name.as_str())
}

/// The fewest hex digits an id is shown with.
const SHORT: usize = 8;

/// An id as its hex digits alone.
fn digits(id: impl std::fmt::Display) -> String {
    id.to_string().replace('-', "")
}

/// A task's id as the output shows it: see [`abbreviate`].
pub(crate) fn task_id(shell: &ShellSnapshot, id: TaskId) -> String {
    abbreviate(shell.tasks.iter().map(|t| t.id), id)
}

/// A thread's id as the output shows it, the way a task's is.
fn thread_id(shell: &ShellSnapshot, id: ThreadId) -> String {
    abbreviate(shell.threads.iter().map(|t| t.id), id)
}

/// The start of `id`, at least [`SHORT`] digits and long enough that no other
/// id in `all` starts the same way. Ids made in the same minute share their
/// first eight digits, so eight are not always enough to name one.
fn abbreviate<I: std::fmt::Display + PartialEq + Copy>(
    all: impl Iterator<Item = I>,
    id: I,
) -> String {
    let full = digits(id);
    let others: Vec<String> = all.filter(|o| *o != id).map(digits).collect();
    let len = (SHORT..full.len())
        .find(|n| others.iter().all(|o| o[..*n] != full[..*n]))
        .unwrap_or(full.len());
    full[..len].to_owned()
}

/// `botd task`: one task in full, or cancels it.
pub fn show(args: Task, flags: &[String]) -> ExitCode {
    run(flags, async move |client| {
        let shell = management(&client).await?;
        let task = find(&shell, &args.id)?;
        if args.cancel {
            let command = BotCommand::CancelTask { task: task.id };
            let outcome = client.bot_command(task.bot, command_id(), command).await;
            accepted("cancelling the task", outcome)?;
            eprintln!("cancelled {}", task_id(&shell, task.id));
            return Ok(());
        }
        let link = match (&args.after, &args.finish_after, &args.not_after) {
            (Some(other), _, _) => Some((other, OrderKind::StartAfter, false)),
            (_, Some(other), _) => Some((other, OrderKind::FinishAfter, false)),
            (_, _, Some(other)) => Some((other, OrderKind::StartAfter, true)),
            _ => None,
        };
        if let Some((other, kind, remove)) = link {
            let after = find(&shell, other)?.id;
            let command = BotCommand::OrderTask {
                task: task.id,
                after,
                kind,
                remove,
            };
            let outcome = client.bot_command(task.bot, command_id(), command).await;
            accepted("ordering the task", outcome)?;
            let (one, two) = (task_id(&shell, task.id), task_id(&shell, after));
            if remove {
                eprintln!("{one} no longer comes after {two}");
            } else {
                eprintln!("{one} {} {two}", kind_words(kind));
            }
            return Ok(());
        }
        let detail = client.read_task(task.id).await.map_err(fail)?;
        if args.json {
            let json = serde_json::to_string_pretty(&detail)
                .map_err(|e| fail(format!("writing JSON: {e}")))?;
            println!("{json}");
            return Ok(());
        }
        for line in describe(&shell, &detail) {
            println!("{line}");
        }
        Ok(())
    })
}

/// The task whose id is `wanted` or starts with it, with or without hyphens,
/// in either case.
fn find<'a>(shell: &'a ShellSnapshot, wanted: &str) -> Result<&'a TaskSummary, Failed> {
    let typed = digits(wanted).to_ascii_lowercase();
    let matching: Vec<&TaskSummary> = shell
        .tasks
        .iter()
        .filter(|t| digits(t.id).starts_with(&typed))
        .collect();
    match matching.as_slice() {
        [one] => Ok(one),
        [] => Err(fail(format!("no task has the id {wanted}"))),
        _ => Err(fail(format!(
            "{wanted} names more than one task; give more of the id"
        ))),
    }
}

/// One task in full, as lines.
fn describe(shell: &ShellSnapshot, detail: &TaskDetail) -> Vec<String> {
    let task = &detail.summary;
    let mut lines = vec![
        format!(
            "{}  {}  {}",
            task.id,
            task.phase.name(),
            bot_name(shell, task)
        ),
        plain(&task.title),
    ];
    if let Some(project) = task.project.and_then(|p| shell.project(p)) {
        let (title, root) = (plain(&project.title), plain(&project.root));
        lines.push(format!("project  {title} ({root})"));
    }
    if let Some(parent) = task.parent {
        let title = shell
            .task(parent)
            .map_or(String::new(), |t| plain(&t.title));
        lines.push(format!("part of  {}  {title}", task_id(shell, parent)));
    }
    if let Some(doing) = task.doing.as_deref().filter(|_| task.phase.is_open()) {
        lines.push(format!("doing    {}", plain(doing)));
    }
    if task.needs_user {
        lines.push("waiting on you".to_owned());
    }
    for link in &task.waiting_on {
        lines.push(format!(
            "waits    to {} on {}",
            match link.kind {
                OrderKind::StartAfter => "start",
                OrderKind::FinishAfter => "finish",
            },
            task_line(shell, link.task)
        ));
    }
    section(&mut lines, "brief", detail.brief.lines().map(plain));
    section(
        &mut lines,
        "journal",
        detail.journal.iter().map(|e| match e.kind {
            JournalKind::Status => format!("{}  {}", utc(e.at.0), plain(&e.line)),
            JournalKind::Note => format!("{}  note: {}", utc(e.at.0), plain(&e.line)),
        }),
    );
    if let Some(outcome) = &detail.outcome {
        lines.push(String::new());
        lines.push(match outcome {
            TaskResult::Done { summary } => format!("outcome  done: {}", plain(summary)),
            TaskResult::Failed { reason } => format!("outcome  failed: {}", plain(reason)),
            TaskResult::Cancelled => "outcome  cancelled".to_owned(),
        });
    }
    section(
        &mut lines,
        "subtasks",
        detail.subtasks.iter().map(|id| task_line(shell, *id)),
    );
    section(
        &mut lines,
        "after",
        task.after
            .iter()
            .map(|link| format!("{:<12}  {}", link.kind.name(), task_line(shell, link.task))),
    );
    section(
        &mut lines,
        "before",
        detail.before.iter().map(|id| task_line(shell, *id)),
    );
    let workers: Vec<&ThreadSummary> = task
        .threads
        .iter()
        .filter_map(|id| shell.thread(*id))
        .collect();
    section(
        &mut lines,
        "threads",
        thread_lines(shell, &workers).into_iter(),
    );
    lines
}

/// What `kind` makes a task do, as `botd task` says it.
const fn kind_words(kind: OrderKind) -> &'static str {
    match kind {
        OrderKind::StartAfter => "starts after",
        OrderKind::FinishAfter => "finishes after",
    }
}

/// A task as one line: its id, its phase and its title.
fn task_line(shell: &ShellSnapshot, id: TaskId) -> String {
    match shell.task(id) {
        Some(t) => format!(
            "{}  {:<9}  {}",
            task_id(shell, t.id),
            t.phase.name(),
            plain(&t.title)
        ),
        None => task_id(shell, id),
    }
}

/// A heading and its lines indented under it, after a blank line, when
/// there are any.
fn section(lines: &mut Vec<String>, heading: &str, body: impl Iterator<Item = String>) {
    let body: Vec<String> = body.collect();
    if body.is_empty() {
        return;
    }
    lines.push(String::new());
    lines.push(heading.to_owned());
    lines.extend(body.into_iter().map(|l| format!("  {l}")));
}

/// A task's threads, each under the thread that started it.
fn thread_lines(shell: &ShellSnapshot, workers: &[&ThreadSummary]) -> Vec<String> {
    tree(workers, |t| t.id, |t| t.parent)
        .into_iter()
        .map(|(depth, thread)| {
            format!(
                "{}{}  {:<7}  {}",
                "  ".repeat(depth),
                thread_id(shell, thread.id),
                status_word(thread),
                plain(&thread.title)
            )
        })
        .collect()
}

fn status_word(thread: &ThreadSummary) -> &'static str {
    use botd_client::protocol::ThreadStatus;
    match thread.status {
        ThreadStatus::Idle | ThreadStatus::Unknown => "idle",
        ThreadStatus::Running => "running",
        ThreadStatus::Waiting => "waiting",
    }
}

#[cfg(test)]
mod tests {
    use botd_client::domain::TaskPhase;

    use super::*;

    #[test]
    fn a_value_with_a_slash_or_a_leading_dot_or_tilde_is_a_path() {
        for path in ["a/b", "/srv/x", "./x", "../x", ".", ".hidden", "~", "~/x"] {
            assert!(is_path(path), "{path}");
        }
        for name in ["notes", "my project", "x-y"] {
            assert!(!is_path(name), "{name}");
        }
        assert_eq!(
            selector(Some("notes")).unwrap(),
            ProjectSelector::Name {
                name: "notes".to_owned()
            }
        );
        assert!(selector(Some("~someone/x")).is_err());
    }

    #[test]
    fn ids_made_in_the_same_minute_are_shown_with_enough_digits_to_tell_them_apart() {
        // Time-ordered ids share their first digits: these two agree on 13.
        let first = TaskId::from_u128(0x01a2_880d_c071_73dd_9e4f_4b23_1111_31b5);
        let second = TaskId::from_u128(0x01a2_880d_c071_7a10_8000_0000_0000_0001);
        let other = TaskId::from_u128(0x62a2_2748_0c05_5a69_852f_db31_11fe_5e5e);
        let all = [first, second, other];
        assert_eq!(abbreviate(all.into_iter(), other), "62a22748");
        assert_eq!(abbreviate(all.into_iter(), first), "01a2880dc07173");
        assert_eq!(abbreviate(all.into_iter(), second), "01a2880dc0717a");
        assert_eq!(abbreviate([first].into_iter(), first), "01a2880d");
    }

    #[test]
    fn a_thread_is_shortened_the_way_a_task_is() {
        let first = ThreadId::from_u128(0x01a2_880d_c071_73dd_9e4f_4b23_1111_31b5);
        let second = ThreadId::from_u128(0x01a2_880d_c071_7a10_8000_0000_0000_0001);
        let all = [first, second];
        assert_eq!(abbreviate(all.into_iter(), first), "01a2880dc07173");
        assert_eq!(abbreviate(all.into_iter(), second), "01a2880dc0717a");
    }

    fn summary(id: u128, title: &str) -> TaskSummary {
        TaskSummary {
            after: Vec::new(),
            waiting_on: Vec::new(),
            id: TaskId::from_u128(id),
            bot: botd_client::domain::BotId::from_u128(1),
            title: title.to_owned(),
            phase: TaskPhase::Working,
            doing: Some("Reading.".to_owned()),
            parent: None,
            project: None,
            open_decisions: 0,
            needs_user: false,
            threads: Vec::new(),
            created_at: botd_client::domain::Timestamp(0),
            updated_at: botd_client::domain::Timestamp(0),
        }
    }

    #[test]
    fn a_task_is_named_by_the_start_of_its_id_in_either_case() {
        let shell = ShellSnapshot {
            tasks: vec![
                summary(0xab12_0000_0000_0000_0000_0000_0000_0001, "one"),
                summary(0xcd34_0000_0000_0000_0000_0000_0000_0002, "two"),
            ],
            ..ShellSnapshot::default()
        };
        for typed in [
            "ab12",
            "AB12",
            "aB12-0000",
            "AB120000000000000000000000000001",
        ] {
            let found = find(&shell, typed).ok().map(|t| t.title.as_str());
            assert_eq!(found, Some("one"), "{typed}");
        }
        assert!(find(&shell, "ef").is_err());
        assert!(find(&shell, "").is_err(), "every id starts with nothing");
    }

    /// What an agent writes cannot move the cursor or set the window's title.
    #[test]
    fn text_an_agent_wrote_is_printed_with_its_control_characters_as_spaces() {
        let hostile = "a\u{1b}]0;title\u{7}b\rc";
        let mut task = summary(0xab12_0000_0000_0000_0000_0000_0000_0001, hostile);
        task.doing = Some(hostile.to_owned());
        let shell = ShellSnapshot {
            tasks: vec![task.clone()],
            ..ShellSnapshot::default()
        };
        let mut lines = render(&shell, &[&task]);
        let detail = TaskDetail {
            summary: task,
            brief: format!("{hostile}\n{hostile}"),
            journal: vec![botd_client::protocol::JournalEntry {
                at: botd_client::domain::Timestamp(0),
                kind: botd_client::protocol::JournalKind::Status,
                line: hostile.to_owned(),
            }],
            outcome: Some(TaskResult::Failed {
                reason: hostile.to_owned(),
            }),
            subtasks: Vec::new(),
            before: Vec::new(),
        };
        lines.extend(describe(&shell, &detail));
        assert!(lines.len() > 8, "{lines:?}");
        for line in &lines {
            assert!(!line.chars().any(char::is_control), "{line:?}");
        }
        assert!(lines[0].ends_with("a ]0;title b c"), "{:?}", lines[0]);
    }

    #[test]
    fn a_tree_puts_children_under_their_parent_and_a_task_with_no_parent_shown_is_a_root() {
        // (id, parent), oldest first.
        let items = [
            (1, None),
            (2, Some(1)),
            (3, None),
            (4, Some(2)),
            (5, Some(1)),
            (6, Some(9)),
        ];
        let walked = tree(&items, |(id, _)| id, |(_, parent)| parent);
        assert_eq!(
            walked
                .iter()
                .map(|(depth, (id, _))| (*depth, *id))
                .collect::<Vec<_>>(),
            [(0, 1), (1, 2), (2, 4), (1, 5), (0, 3), (0, 6)]
        );
    }
}
