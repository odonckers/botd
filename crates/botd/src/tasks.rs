//! `bot run`, `bot tasks` and `bot task`: handing a bot work and following it.

use std::path::Path;
use std::process::ExitCode;

use botd_client::domain::{BotCommand, BotName, TaskId, TaskPhase};
use botd_client::protocol::{
    ProjectSelector, ShellSnapshot, TaskDetail, TaskResult, TaskSummary, ThreadSummary,
};
use botd_client::{Client, NewTask, SyncState, command_id};
use clap::Args;

use crate::session::{self, Failed, accepted, fail, project_folder, run, shell};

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
    /// The work, in your own words. `-`, or nothing on a command line whose
    /// input is not a terminal, reads it from standard input.
    prompt: Vec<String>,
}

#[derive(Args)]
pub struct Tasks {
    /// Show finished tasks too.
    #[arg(long)]
    all: bool,
    /// Show only this bot's tasks.
    #[arg(long, value_name = "NAME")]
    bot: Option<String>,
    /// Print JSON, for scripts.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
pub struct Task {
    /// The task: its id, or a unique prefix of it.
    id: String,
    /// Cancel the task, and the subtasks under it.
    #[arg(long)]
    cancel: bool,
    /// Print JSON, for scripts.
    #[arg(long, conflicts_with = "cancel")]
    json: bool,
}

/// `bot run`: files the work with a bot and prints the task's id.
pub fn hand_over(args: Run, flags: &[String]) -> ExitCode {
    let prompt = match prompt(&args.prompt) {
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
        let new = NewTask {
            prompt,
            bot,
            project: Some(project),
            title: args.title,
        };
        let (task, owner) = client.submit_task(command_id(), new).await.map_err(fail)?;
        println!("{task}");
        let shell = shell(&client).await?;
        let name = shell.bot(owner).map_or("the bot", |b| b.name.as_str());
        eprintln!("{name} took the task");
        if args.wait {
            follow(&client, task).await?;
        }
        Ok(())
    })
}

/// The prompt from the words, or from standard input for `-` and for no
/// words on a command line that is not a terminal.
fn prompt(words: &[String]) -> std::io::Result<Option<String>> {
    match words {
        [dash] if dash == "-" => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
            let text = text.trim();
            Ok((!text.is_empty()).then(|| text.to_owned()))
        }
        _ => session::prompt(words),
    }
}

/// Whether `--project` names a path rather than a project.
fn is_path(value: &str) -> bool {
    value.contains('/') || value.starts_with('.') || value.starts_with('~')
}

/// The project a task runs in: the one `--project` names, or the one around
/// the current directory.
fn selector(given: Option<&str>) -> Result<ProjectSelector, String> {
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

/// What decides whether the task has something new to print.
#[derive(Clone, PartialEq, Eq)]
struct Seen {
    phase: TaskPhase,
    doing: Option<String>,
    needs_user: bool,
}

impl From<&TaskSummary> for Seen {
    fn from(task: &TaskSummary) -> Self {
        Self {
            phase: task.phase,
            doing: task.doing.clone(),
            needs_user: task.needs_user,
        }
    }
}

/// Prints each status line as the bot reports it, then the outcome. Ends
/// `Ok` when the task is done.
async fn follow(client: &Client, task: TaskId) -> Result<(), Failed> {
    let mut shell = client.subscribe_shell();
    let mut seen: Option<Seen> = None;
    let mut printed = 0;
    loop {
        let now = {
            let view = shell.view();
            match (&view.sync, &view.mirror) {
                (SyncState::Failed(e), _) => return Err(fail(e)),
                (_, Some(mirror)) => mirror.shell.task(task).map(Seen::from),
                _ => None,
            }
        };
        if now.is_some() && now != seen {
            let detail = client.read_task(task).await.map_err(fail)?;
            for entry in detail.journal.iter().skip(printed) {
                println!("{}", entry.line);
            }
            printed = detail.journal.len();
            if now.as_ref().is_some_and(|n| n.needs_user)
                && seen.as_ref().is_none_or(|s| !s.needs_user)
            {
                eprintln!("the task is waiting on you; `bot decide` lists what");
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
            println!("{summary}");
            Ok(())
        }
        TaskResult::Failed { reason } => Err(fail(format!("the task failed: {reason}"))),
        TaskResult::Cancelled => Err(fail("the task was cancelled")),
    }
}

/// `bot tasks`: the tasks as a tree.
pub fn list(args: &Tasks, flags: &[String]) -> ExitCode {
    run(flags, async move |client| {
        let shell = shell(&client).await?;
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
            .collect();
        if args.json {
            let json = serde_json::to_string_pretty(&shown)
                .map_err(|e| fail(format!("writing JSON: {e}")))?;
            println!("{json}");
            return Ok(());
        }
        if shown.is_empty() {
            eprintln!("no tasks; hand a bot work with `bot run`");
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
                short(shell, task.id),
                task.phase.name(),
                bot_name(shell, task),
                task.title,
            );
            if let Some(doing) = task.doing.as_deref().filter(|_| task.phase.is_open()) {
                line.push_str("  - ");
                line.push_str(doing);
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

/// The start of `id`, at least [`SHORT`] digits and long enough that no other
/// task's id starts the same way. Ids a bot makes in the same minute share
/// their first eight digits, so eight are not always enough to name one.
fn short(shell: &ShellSnapshot, id: TaskId) -> String {
    abbreviate(shell.tasks.iter().map(|t| t.id), id)
}

fn abbreviate(all: impl Iterator<Item = TaskId>, id: TaskId) -> String {
    let full = digits(id);
    let others: Vec<String> = all.filter(|o| *o != id).map(digits).collect();
    let len = (SHORT..full.len())
        .find(|n| others.iter().all(|o| o[..*n] != full[..*n]))
        .unwrap_or(full.len());
    full[..len].to_owned()
}

/// `bot task`: one task in full, or cancels it.
pub fn show(args: Task, flags: &[String]) -> ExitCode {
    run(flags, async move |client| {
        let shell = shell(&client).await?;
        let task = find(&shell, &args.id)?;
        if args.cancel {
            let command = BotCommand::CancelTask { task: task.id };
            let outcome = client.bot_command(task.bot, command_id(), command).await;
            accepted("cancelling the task", outcome)?;
            eprintln!("cancelled {}", short(&shell, task.id));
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

/// The task whose id is `wanted` or starts with it, with or without hyphens.
fn find<'a>(shell: &'a ShellSnapshot, wanted: &str) -> Result<&'a TaskSummary, Failed> {
    let typed = digits(wanted);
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
        task.title.clone(),
    ];
    if let Some(project) = task.project.and_then(|p| shell.project(p)) {
        lines.push(format!("project  {} ({})", project.title, project.root));
    }
    if let Some(parent) = task.parent {
        let title = shell.task(parent).map_or("", |t| t.title.as_str());
        lines.push(format!("part of  {}  {title}", short(shell, parent)));
    }
    if let Some(doing) = task.doing.as_deref().filter(|_| task.phase.is_open()) {
        lines.push(format!("doing    {doing}"));
    }
    if task.needs_user {
        lines.push("waiting on you".to_owned());
    }
    section(&mut lines, "brief", detail.brief.lines().map(str::to_owned));
    section(
        &mut lines,
        "journal",
        detail
            .journal
            .iter()
            .map(|e| format!("{}  {}", utc(e.at.0), e.line)),
    );
    if let Some(outcome) = &detail.outcome {
        lines.push(String::new());
        lines.push(match outcome {
            TaskResult::Done { summary } => format!("outcome  done: {summary}"),
            TaskResult::Failed { reason } => format!("outcome  failed: {reason}"),
            TaskResult::Cancelled => "outcome  cancelled".to_owned(),
        });
    }
    section(
        &mut lines,
        "subtasks",
        detail.subtasks.iter().map(|id| match shell.task(*id) {
            Some(t) => format!("{}  {:<9}  {}", short(shell, t.id), t.phase.name(), t.title),
            None => short(shell, *id),
        }),
    );
    let workers: Vec<&ThreadSummary> = task
        .threads
        .iter()
        .filter_map(|id| shell.thread(*id))
        .collect();
    section(&mut lines, "threads", thread_lines(&workers).into_iter());
    lines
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
fn thread_lines(workers: &[&ThreadSummary]) -> Vec<String> {
    tree(workers, |t| t.id, |t| t.parent)
        .into_iter()
        .map(|(depth, thread)| {
            format!(
                "{}{}  {:<7}  {}",
                "  ".repeat(depth),
                crate::log::short(&thread.id.to_string()),
                status_word(thread),
                thread.title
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

/// A time as `2026-06-01 12:00:01`, in UTC, from milliseconds since the
/// epoch.
fn utc(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days since 1970-01-01 to a calendar date, by Howard Hinnant's method.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_in_utc_to_the_second() {
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_800_000_000_999), "2027-01-15 08:00:00");
        // A leap day, and the second before a year ends.
        assert_eq!(utc(1_709_164_800_000), "2024-02-29 00:00:00");
        assert_eq!(utc(1_735_689_599_000), "2024-12-31 23:59:59");
        assert_eq!(utc(-1000), "1969-12-31 23:59:59");
    }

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
