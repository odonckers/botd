//! `bot log`: read what botd did, step by step, from the server's activity
//! log. The server answers as the caller: you read everything, and an agent
//! that runs `bot log` reads only the steps of its own session.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::process::ExitCode;
use std::time::Duration;

use botd_client::protocol::{
    ActivityAnswer, ActivityBound, ActivityCursor, ActivityFilter, ActivityOrder, ActivityOrderBy,
    ActivityPhase, ActivityQuery, ActivityRow, ActivitySelect, ActivityTime, SpanRow,
};
use botd_client::{Client, CommandError};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::Value;
use uuid::Uuid;

use crate::session::{Failed, fail, run, try_shell};

/// How long `-f` waits between questions.
const POLL: Duration = Duration::from_secs(1);

/// The widest page the server gives.
const PAGE: u32 = 1000;

/// How wide the kind column is. A longer kind is not cut.
const KIND_WIDTH: usize = 24;

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct LogArgs {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    list: List,
}

#[derive(Subcommand)]
enum Command {
    /// Show one step, or one span, in full, with its body.
    Show {
        /// The row's id, or the last eight or more hex digits of it, which
        /// the listing prints.
        id: String,
        /// Print the row as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run one read-only SQL statement against the `activity` and `spans`
    /// views, and the `events` and `steps` tables.
    Sql {
        statement: String,
        /// At most this many rows, 1 to 1000. Default 1000.
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..=1000))]
        limit: Option<u16>,
        /// Print the columns and rows as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete the steps recorded before a date. Never deletes an event. Only
    /// you may.
    Prune {
        /// A duration ago (30s, 15m, 2h, 7d, 1w), a date (2026-06-01) or an
        /// RFC 3339 instant.
        #[arg(long, value_name = "WHEN", required = true)]
        before: ActivityBound,
    },
}

/// What to list. Every filter given must hold.
#[derive(Args)]
struct List {
    /// Only this bot's steps, by its name or its id.
    #[arg(long)]
    bot: Option<String>,
    /// Only this session's steps. A session's id is its thread's.
    #[arg(long)]
    session: Option<String>,
    /// Only this thread's steps, by its full id.
    #[arg(long)]
    thread: Option<String>,
    /// Only this task's steps. Nothing matches until tasks exist.
    #[arg(long)]
    task: Option<String>,
    /// Only this kind, where `*` matches any run of characters, as in
    /// `provider.*`. Repeatable: a step matches any one.
    #[arg(long, value_name = "PATTERN")]
    kind: Vec<String>,
    /// Only steps since a duration ago (30s, 15m, 2h, 7d, 1w), a date or an
    /// RFC 3339 instant.
    #[arg(long, value_name = "WHEN", conflicts_with = "follow")]
    since: Option<ActivityBound>,
    /// Only steps up to a duration ago, a date or an RFC 3339 instant.
    #[arg(long, value_name = "WHEN", conflicts_with = "follow")]
    until: Option<ActivityBound>,
    /// Only steps whose summary or body holds this text, ignoring case.
    #[arg(long)]
    grep: Option<String>,
    #[command(flatten)]
    spans: Spans,
    /// Which end to start from. By default the newest steps, oldest of them
    /// first. Give the same order as the call that printed a cursor.
    #[arg(long, value_enum, conflicts_with = "follow")]
    order: Option<Order>,
    /// At most this many, 1 to 1000.
    #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u16).range(1..=1000))]
    limit: u16,
    /// Continue after the cursor an earlier answer printed.
    #[arg(long, value_name = "CURSOR", conflicts_with = "follow")]
    after: Option<ActivityCursor>,
    /// Print one JSON object per line.
    #[arg(long)]
    json: bool,
    /// Print the last steps, then each new one as it is recorded.
    #[arg(short, long)]
    follow: bool,
}

/// Spans in place of steps.
#[derive(Args)]
struct Spans {
    /// List spans, such as a wait for the model, with how long each ran,
    /// in place of steps.
    #[arg(long = "spans", conflicts_with = "follow")]
    all: bool,
    /// List the spans that have not ended.
    #[arg(long, conflicts_with = "follow")]
    open: bool,
}

impl Spans {
    fn select(&self) -> ActivitySelect {
        match (self.open, self.all) {
            (true, _) => ActivitySelect::OpenSpans,
            (false, true) => ActivitySelect::Spans,
            (false, false) => ActivitySelect::Rows,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Order {
    /// Oldest first, from the oldest step.
    Asc,
    /// Newest first, from the newest step.
    Desc,
}

/// How a listing is read, which `--order` names, or does not.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// The newest steps, oldest of them first, as a log is read. What
    /// no `--order` asks for.
    Tail,
    /// From the oldest step on.
    FromOldest,
    /// From the newest step back.
    FromNewest,
}

impl Reading {
    fn of(order: Option<Order>) -> Self {
        match order {
            None => Self::Tail,
            Some(Order::Asc) => Self::FromOldest,
            Some(Order::Desc) => Self::FromNewest,
        }
    }

    /// The order the server is asked for. A tail asks for the newest and
    /// prints them reversed.
    fn asks(self) -> ActivityOrder {
        match self {
            Self::FromOldest => ActivityOrder::Asc,
            Self::Tail | Self::FromNewest => ActivityOrder::Desc,
        }
    }

    fn prints_reversed(self) -> bool {
        self == Self::Tail
    }

    /// The flag that repeats this reading, with its space, for a hint.
    fn flag(self) -> &'static str {
        match self {
            Self::Tail => "",
            Self::FromOldest => " --order asc",
            Self::FromNewest => " --order desc",
        }
    }

    /// What the rest of the log is, for a hint.
    fn rest(self) -> &'static str {
        match self {
            Self::FromOldest => "newer",
            Self::Tail | Self::FromNewest => "older",
        }
    }
}

pub fn log(args: LogArgs, flags: &[String]) -> ExitCode {
    run(flags, async move |client| match args.command {
        None => list(&client, args.list).await,
        Some(Command::Show { id, json }) => show(&client, id, json).await,
        Some(Command::Sql {
            statement,
            limit,
            json,
        }) => sql(&client, statement, limit, json).await,
        Some(Command::Prune { before }) => prune(&client, before).await,
    })
}

async fn list(client: &Client, mut args: List) -> Result<(), Failed> {
    let names = Names::read(client).await;
    if let Some(wanted) = args.bot.take() {
        args.bot = Some(names.id_of(&wanted).unwrap_or_else(|| {
            // No step holds it, so none is listed; saying why spares a
            // reader a typo that looks like a quiet bot.
            eprintln!(
                "no bot is called {wanted}; a bot the server no longer lists is asked for by its id"
            );
            wanted
        }));
    }
    if args.follow {
        return follow(client, &args, &names).await;
    }
    let reading = Reading::of(args.order);
    let filter = ActivityFilter {
        order: reading.asks(),
        after: args.after.clone(),
        ..filter_of(&args)
    };
    let (any, next) = match ask(client, ActivityQuery::Filter(Box::new(filter))).await? {
        ActivityAnswer::Rows { rows, next } => {
            (print_page(rows, reading, args.json, &names)?, next)
        }
        ActivityAnswer::Spans { spans, next } => {
            (print_page(spans, reading, args.json, &names)?, next)
        }
        other => return Err(fail(format!("the server answered with {other:?}"))),
    };
    if !any {
        eprintln!("no steps match");
    }
    if let Some(cursor) = next {
        eprintln!(
            "{} steps follow: add --after '{cursor}'{}",
            reading.rest(),
            reading.flag()
        );
    }
    Ok(())
}

/// The filter the flags ask for, with the order and the cursor left to the
/// caller.
fn filter_of(args: &List) -> ActivityFilter {
    ActivityFilter {
        bot: args.bot.clone(),
        session: args.session.clone(),
        thread: args.thread.clone(),
        task: args.task.clone(),
        kind: args.kind.clone(),
        since: args.since.clone(),
        until: args.until.clone(),
        grep: args.grep.clone(),
        order: ActivityOrder::Asc,
        order_by: ActivityOrderBy::At,
        limit: Some(u32::from(args.limit)),
        after: None,
        select: args.spans.select(),
    }
}

/// The last steps, then every new one. It asks again each [`POLL`] for the
/// rows written after the last it printed, and prints them. It asks and does
/// not subscribe: a subscription carries events, and the server has no
/// stream of steps.
///
/// It goes by when a row was written and not by when its step happened. A
/// step is stamped when it happens and written a moment later, or much later
/// when the database was away, so a window of recent times would miss it.
async fn follow(client: &Client, args: &List, names: &Names) -> Result<(), Failed> {
    let mut last = filter_of(args);
    last.order_by = ActivityOrderBy::Written;
    last.order = ActivityOrder::Desc;
    let ActivityAnswer::Rows { mut rows, .. } =
        ask(client, ActivityQuery::Filter(Box::new(last))).await?
    else {
        return Err(fail("the server did not answer with steps"));
    };
    rows.reverse();
    let mut cursor = rows.last().map(written_cursor);
    print_all(&rows, args.json, names)?;
    loop {
        tokio::time::sleep(POLL).await;
        // A page at a time, until there is no more.
        loop {
            let mut page = filter_of(args);
            page.order_by = ActivityOrderBy::Written;
            page.limit = Some(PAGE);
            page.after.clone_from(&cursor);
            let (rows, more) = match ask(client, ActivityQuery::Filter(Box::new(page))).await {
                Ok(ActivityAnswer::Rows { rows, next }) => (rows, next.is_some()),
                Ok(_) => return Err(fail("the server did not answer with steps")),
                // The client reconnects by itself; a read is safe to repeat.
                Err(Failed(_)) if !client_up(client) => break,
                Err(failed) => return Err(failed),
            };
            if let Some(row) = rows.last() {
                cursor = Some(written_cursor(row));
            }
            print_all(&rows, args.json, names)?;
            if !more {
                break;
            }
        }
    }
}

/// The cursor that reads on from `row`, in the order rows are written.
fn written_cursor(row: &ActivityRow) -> ActivityCursor {
    row.cursor(ActivityOrderBy::Written)
}

/// Whether the client holds a connection now.
fn client_up(client: &Client) -> bool {
    matches!(
        *client.status().borrow(),
        botd_client::Status::Connected { .. }
    )
}

async fn show(client: &Client, id: String, json: bool) -> Result<(), Failed> {
    match ask(client, ActivityQuery::Show { id }).await? {
        ActivityAnswer::Row { row } if json => put(&to_json(&*row)?),
        ActivityAnswer::Span { span } if json => put(&to_json(&*span)?),
        ActivityAnswer::Row { row } => put(&shown_row(&row, &Names::read(client).await)),
        ActivityAnswer::Span { span } => put(&shown_span(&span, &Names::read(client).await)),
        other => Err(fail(format!("the server answered with {other:?}"))),
    }
}

async fn sql(
    client: &Client,
    statement: String,
    limit: Option<u16>,
    json: bool,
) -> Result<(), Failed> {
    let query = ActivityQuery::Sql {
        statement,
        limit: limit.map(u32::from),
    };
    let ActivityAnswer::Sql {
        columns,
        rows,
        truncated,
    } = ask(client, query).await?
    else {
        return Err(fail("the server did not answer with rows"));
    };
    if json {
        let object = serde_json::json!({"columns": columns, "rows": rows, "truncated": truncated});
        put(&to_json(&object)?)?;
    } else {
        put(&columns
            .iter()
            .map(|c| plain(c))
            .collect::<Vec<_>>()
            .join("\t"))?;
        for row in &rows {
            put(&row.iter().map(cell).collect::<Vec<_>>().join("\t"))?;
        }
    }
    if truncated {
        eprintln!("the statement has more rows than the limit; add a limit or a WHERE");
    }
    Ok(())
}

async fn prune(client: &Client, before: ActivityBound) -> Result<(), Failed> {
    let steps = client.prune_activity(before.clone()).await.map_err(fail)?;
    eprintln!("pruned {steps} steps recorded before {before}");
    Ok(())
}

pub(crate) async fn ask(client: &Client, query: ActivityQuery) -> Result<ActivityAnswer, Failed> {
    client.query_activity(query).await.map_err(|e| match e {
        CommandError::Server { message, .. } => fail(message),
        other => fail(other),
    })
}

// ---- Output ------------------------------------------------------------------

/// Writes one line. A reader that stopped reading, as `head` does, ends the
/// command without a failure.
fn put(text: &str) -> Result<(), Failed> {
    match writeln!(io::stdout().lock(), "{text}") {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Err(Failed(ExitCode::SUCCESS)),
        Err(e) => Err(fail(format!("writing the output: {e}"))),
    }
}

fn to_json(value: &impl serde::Serialize) -> Result<String, Failed> {
    serde_json::to_string(value).map_err(|e| fail(format!("writing JSON: {e}")))
}

/// A row or a span, which a listing prints a line for, or as JSON.
trait Line: serde::Serialize {
    fn line(&self, names: &Names) -> String;
}

impl Line for ActivityRow {
    fn line(&self, names: &Names) -> String {
        row_line(self, names)
    }
}

impl Line for SpanRow {
    fn line(&self, names: &Names) -> String {
        span_line(self, names)
    }
}

fn print_all<T: Line>(items: &[T], json: bool, names: &Names) -> Result<(), Failed> {
    for item in items {
        put(&if json {
            to_json(item)?
        } else {
            item.line(names)
        })?;
    }
    Ok(())
}

/// Prints a page in the order `reading` reads, and says whether it had
/// anything.
fn print_page<T: Line>(
    mut items: Vec<T>,
    reading: Reading,
    json: bool,
    names: &Names,
) -> Result<bool, Failed> {
    if reading.prints_reversed() {
        items.reverse();
    }
    print_all(&items, json, names)?;
    Ok(!items.is_empty())
}

/// One line for a step: its short id, the time, a mark for the start or the
/// end of a span, the kind, whose it is, and what it says.
fn row_line(row: &ActivityRow, names: &Names) -> String {
    let mark = match row.phase {
        ActivityPhase::Start => '>',
        ActivityPhase::End => '<',
        ActivityPhase::Point | ActivityPhase::Unknown => ' ',
    };
    format!(
        "{}  {}  {mark} {:<KIND_WIDTH$}  {:<17}  {}",
        short_id(row.id),
        clock(&row.at),
        row.kind,
        whose(row.bot.as_deref(), row.thread.as_deref(), names),
        plain(&row.summary)
    )
}

/// One line for a span: as a step's, with how long it ran in place of the
/// mark.
fn span_line(span: &SpanRow, names: &Names) -> String {
    let ran = match (span.open, span.duration_ms) {
        (false, Some(ms)) => length(ms),
        _ => "open".to_owned(),
    };
    format!(
        "{}  {}  {:<KIND_WIDTH$}  {:<17}  {ran:>8}  {}",
        short_id(span.start_id),
        clock(&span.started),
        span.kind,
        whose(span.bot.as_deref(), span.thread.as_deref(), names),
        plain(&span.summary)
    )
}

/// The bot's name, then the end of the thread's id, or a dash.
fn whose(bot: Option<&str>, thread: Option<&str>, names: &Names) -> String {
    match (bot.map(|id| names.name(id)), thread) {
        (Some(bot), Some(thread)) => format!("{bot}/{}", short(thread)),
        (Some(bot), None) => bot.to_owned(),
        (None, Some(thread)) => short(thread).to_owned(),
        (None, None) => "-".to_owned(),
    }
}

/// The names of the server's bots by id. A step holds the id of its bot,
/// which survives a rename; a listing shows the name.
#[derive(Default)]
struct Names(BTreeMap<String, String>);

impl Names {
    /// The bots the server lists. None when it will not say, as it will not
    /// to an agent, which can still name a bot by its id.
    async fn read(client: &Client) -> Self {
        try_shell(client).await.map_or_else(
            |_| Self::default(),
            |shell| {
                Self(
                    shell
                        .bots
                        .iter()
                        .map(|b| (b.id.to_string(), b.name.clone()))
                        .collect(),
                )
            },
        )
    }

    /// What a bot is called in a listing: its name, or the end of its id
    /// for one the server no longer lists.
    fn name<'a>(&'a self, id: &'a str) -> &'a str {
        self.0.get(id).map_or_else(|| short(id), String::as_str)
    }

    /// A bot in a step shown in full: its name and its id.
    fn label(&self, id: &str) -> String {
        self.0
            .get(id)
            .map_or_else(|| id.to_owned(), |name| format!("{name} ({id})"))
    }

    /// The id of the bot `--bot` names, which is given as a name or an id.
    /// `None` for a name the server does not list.
    fn id_of(&self, wanted: &str) -> Option<String> {
        if let Ok(id) = Uuid::parse_str(wanted) {
            return Some(id.to_string());
        }
        self.0
            .iter()
            .find_map(|(id, name)| (name == wanted).then(|| id.clone()))
    }
}

/// The last eight hex digits of an id, which `bot log show` takes.
pub(crate) fn short(id: &str) -> &str {
    let digits = id.bytes().filter(u8::is_ascii_hexdigit).count();
    if digits < 8 {
        return id;
    }
    // Eight digits back from the end, past any dashes between them.
    let mut seen = 0;
    for (at, byte) in id.bytes().enumerate().rev() {
        if byte.is_ascii_hexdigit() {
            seen += 1;
            if seen == 8 {
                return &id[at..];
            }
        }
    }
    id
}

/// The last eight hex digits of an id.
fn short_id(id: Uuid) -> String {
    short(&id.to_string()).to_owned()
}

/// An instant as `2026-06-01 12:00:01.234`, in UTC, from the server's RFC
/// 3339 text. Text of another shape is kept as it is.
fn clock(at: &ActivityTime) -> String {
    let at = at.as_str();
    let Some((date, rest)) = at.split_once('T') else {
        return at.to_owned();
    };
    let time = rest.split(['+', 'Z']).next().unwrap_or(rest);
    let (whole, fraction) = time.split_once('.').unwrap_or((time, ""));
    let millis: String = fraction.chars().chain("000".chars()).take(3).collect();
    format!("{date} {whole}.{millis}")
}

/// A span's length as its largest two units, such as `250ms`, `1.25s`,
/// `2m03s` or `1h05m`.
fn length(ms: f64) -> String {
    let ms = ms.max(0.0);
    if ms < 1000.0 {
        return format!("{ms:.0}ms");
    }
    let seconds = ms / 1000.0;
    if seconds < 60.0 {
        return format!("{seconds:.2}s");
    }
    let whole = Duration::try_from_secs_f64(seconds).map_or(0, |d| d.as_secs());
    if whole < 3600 {
        return format!("{}m{:02}s", whole / 60, whole % 60);
    }
    format!("{}h{:02}m", whole / 3600, whole % 3600 / 60)
}

/// Text for a line on a terminal: the control characters a prompt or a
/// reply may hold, escape sequences among them, become spaces, so what the
/// log holds cannot move the cursor or retitle the window.
fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// A cell of a statement's answer, as text.
fn cell(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::String(text) => plain(text),
        other => plain(&other.to_string()),
    }
}

/// A step in full: its fields, then its body as JSON.
fn shown_row(row: &ActivityRow, names: &Names) -> String {
    let mut out = Fields::default();
    out.add("id", Some(&row.id.to_string()));
    out.add("at", Some(row.at.as_str()));
    out.add("written", Some(row.written.as_str()));
    out.add("kind", Some(&row.kind));
    let phase = match row.phase {
        ActivityPhase::Start => Some("start"),
        ActivityPhase::End => Some("end"),
        ActivityPhase::Point | ActivityPhase::Unknown => None,
    };
    out.add("phase", phase);
    out.add(
        "bot",
        row.bot.as_deref().map(|id| names.label(id)).as_deref(),
    );
    out.add("session", row.session.as_deref());
    out.add("thread", row.thread.as_deref());
    out.add("task", row.task.as_deref());
    out.add("turn", row.turn.as_deref());
    out.add("span", row.span.map(|id| id.to_string()).as_deref());
    out.add("origin", Some(&row.origin.to_string()));
    out.add("summary", Some(&row.summary));
    out.body("body", row.body.as_ref(), row.body_unreadable.as_deref());
    out.0
}

/// A span in full: its fields, then the bodies of its two ends as JSON.
fn shown_span(span: &SpanRow, names: &Names) -> String {
    let mut out = Fields::default();
    out.add("span", Some(&span.span.to_string()));
    out.add("kind", Some(&span.kind));
    out.add("started", Some(span.started.as_str()));
    out.add("ended", span.ended.as_ref().map(ActivityTime::as_str));
    let ran = span.duration_ms.map(length);
    out.add("ran", ran.as_deref());
    out.add(
        "bot",
        span.bot.as_deref().map(|id| names.label(id)).as_deref(),
    );
    out.add("session", span.session.as_deref());
    out.add("thread", span.thread.as_deref());
    out.add("task", span.task.as_deref());
    out.add("turn", span.turn.as_deref());
    out.add("origin", Some(&span.origin.to_string()));
    out.add("summary", Some(&span.summary));
    out.add("start", Some(&span.start_id.to_string()));
    out.add("end", span.end_id.map(|id| id.to_string()).as_deref());
    out.body(
        "start body",
        span.start_body.as_ref(),
        span.start_body_unreadable.as_deref(),
    );
    out.body(
        "end body",
        span.end_body.as_ref(),
        span.end_body_unreadable.as_deref(),
    );
    out.0
}

/// The text of a step shown in full, built a field at a time.
#[derive(Default)]
struct Fields(String);

impl Fields {
    fn add(&mut self, name: &str, value: Option<&str>) {
        if let Some(value) = value {
            let _ = writeln!(self.0, "{name:<8}  {}", plain(value));
        }
    }

    /// A body is JSON, so a control character in it is already escaped.
    fn body(&mut self, name: &str, body: Option<&Value>, unreadable: Option<&str>) {
        if let Some(body) = body {
            let text = serde_json::to_string_pretty(body).unwrap_or_default();
            let _ = writeln!(self.0, "{name}:\n{text}");
        }
        if let Some(why) = unreadable {
            let _ = writeln!(
                self.0,
                "{name}: kept in a file that cannot be read: {}",
                plain(why)
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use serde_json::json;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        log: LogArgs,
    }

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("log").chain(args.iter().copied()))
    }

    fn row(id: &str, at: &str, kind: &str, summary: &str) -> ActivityRow {
        serde_json::from_value(json!({
            "id": id, "at": at, "written": at, "kind": kind, "phase": "point",
            "origin": {"by": "daemon"}, "summary": summary,
        }))
        .unwrap()
    }

    #[test]
    fn a_short_id_is_the_last_eight_hex_digits() {
        assert_eq!(short("00000000-0000-8000-8000-0123456789ab"), "456789ab");
        assert_eq!(short("12345678"), "12345678");
        assert_eq!(short("abc"), "abc");
        // Dashes between the last digits do not count as digits.
        assert_eq!(short("aaaa-bbbb-cccc"), "bbbb-cccc");
    }

    /// A step holds the id of its bot, which a rename leaves as it is, so the
    /// flag takes the name or the id and a listing shows the name.
    #[test]
    fn a_bot_is_asked_for_by_name_or_id_and_listed_by_name() {
        let id = "00000000-0000-7000-8000-0000000000b1";
        let gone = "00000000-0000-7000-8000-0000000000c2";
        let names = Names(BTreeMap::from([(id.to_owned(), "scout".to_owned())]));
        assert_eq!(names.id_of("scout").as_deref(), Some(id));
        assert_eq!(names.id_of(id).as_deref(), Some(id));
        assert_eq!(names.id_of(&id.to_uppercase()).as_deref(), Some(id));
        // An id the server no longer lists is still one that can be asked for.
        assert_eq!(names.id_of(gone).as_deref(), Some(gone));
        assert_eq!(names.id_of("nobody"), None);
        assert_eq!(Names::default().id_of("scout"), None);

        let thread = "11111111-2222-4333-8444-555555555555";
        assert_eq!(whose(Some(id), Some(thread), &names), "scout/55555555");
        assert_eq!(whose(Some(id), None, &names), "scout");
        assert_eq!(whose(Some(gone), None, &names), short(gone));
        assert_eq!(whose(None, None, &names), "-");
    }

    #[test]
    fn a_time_reads_to_the_millisecond_in_utc() {
        let clock = |text: &str| clock(&ActivityTime::parse(text).unwrap());
        assert_eq!(
            clock("2026-06-01T12:00:01.234567+00:00"),
            "2026-06-01 12:00:01.234"
        );
        assert_eq!(
            clock("2026-06-01T12:00:01.5+00:00"),
            "2026-06-01 12:00:01.500"
        );
        assert_eq!(clock("2026-06-01T12:00:01Z"), "2026-06-01 12:00:01.000");
        assert_eq!(clock("2026-06-01"), "2026-06-01");
    }

    #[test]
    fn a_length_uses_its_largest_units() {
        assert_eq!(length(0.4), "0ms");
        assert_eq!(length(250.0), "250ms");
        assert_eq!(length(1250.0), "1.25s");
        assert_eq!(length(123_000.0), "2m03s");
        assert_eq!(length(3_900_000.0), "1h05m");
        assert_eq!(length(-5.0), "0ms");
    }

    /// What a prompt or a reply holds cannot move the cursor or set the
    /// window's title.
    #[test]
    fn control_characters_never_reach_the_terminal() {
        let hostile = "a\u{1b}]0;title\u{7}b\nc\td";
        let line = row_line(
            &row(
                "00000000-0000-8000-8000-0123456789ab",
                "2026-06-01T12:00:01Z",
                "prompt.sent",
                hostile,
            ),
            &Names::default(),
        );
        assert!(!line.chars().any(char::is_control), "{line:?}");
        assert!(line.ends_with("a ]0;title b c d"), "{line:?}");
        assert_eq!(cell(&json!("x\u{1b}[2Jy")), "x [2Jy");
        assert_eq!(cell(&Value::Null), "NULL");
        assert_eq!(cell(&json!(3)), "3");
    }

    #[test]
    fn a_step_is_one_line_with_its_ids_and_a_span_one_with_its_length() {
        let mut step = row(
            "00000000-0000-8000-8000-0123456789ab",
            "2026-06-01T12:00:01.25Z",
            "provider.call",
            "calling the model",
        );
        step.phase = ActivityPhase::Start;
        step.thread = Some("11111111-2222-4333-8444-555555555555".to_owned());
        let line = row_line(&step, &Names::default());
        assert!(
            line.starts_with("456789ab  2026-06-01 12:00:01.250  > provider.call"),
            "{line}"
        );
        assert!(line.contains("55555555"), "{line}");
        assert!(line.ends_with("calling the model"), "{line}");

        let span: SpanRow = serde_json::from_value(json!({
            "span": "00000000-0000-8000-8000-0000000000bb", "kind": "model.wait",
            "origin": {}, "summary": "waiting",
            "started": "2026-06-01T12:00:01Z", "ended": "2026-06-01T12:00:03Z",
            "duration_ms": 2000.0, "open": false,
            "start_id": "00000000-0000-8000-8000-0000000000aa",
        }))
        .unwrap();
        assert!(
            span_line(&span, &Names::default()).contains("2.00s"),
            "{}",
            span_line(&span, &Names::default())
        );
        let open = SpanRow {
            open: true,
            duration_ms: None,
            ..span
        };
        assert!(
            span_line(&open, &Names::default()).contains("open"),
            "{}",
            span_line(&open, &Names::default())
        );
    }

    #[test]
    fn the_flags_parse_and_the_ones_that_cannot_go_together_are_refused() {
        let all = parse(&[
            "--bot",
            "scout",
            "--kind",
            "provider.*",
            "--kind",
            "tool.*",
            "--since",
            "2h",
            "--grep",
            "ls",
            "--limit",
            "5",
            "--order",
            "desc",
            "--json",
        ])
        .unwrap();
        assert_eq!(all.log.list.kind, ["provider.*", "tool.*"]);
        assert_eq!(all.log.list.limit, 5);
        assert!(all.log.list.json);
        assert!(parse(&["-f"]).is_ok());
        assert!(parse(&["-f", "--json", "--kind", "tool.*"]).is_ok());
        for refused in [
            &["-f", "--spans"][..],
            &["-f", "--open"],
            &["-f", "--since", "1h"],
            &["-f", "--until", "1h"],
            &["-f", "--order", "asc"],
            &["-f", "--after", "x|y"],
            &["--limit", "0"],
            &["--limit", "1001"],
            &["--order", "sideways"],
            &["show"],
            &["prune"],
            &["--bot", "scout", "show", "12345678"],
        ] {
            assert!(parse(refused).is_err(), "{refused:?}");
        }
        assert!(parse(&["show", "12345678", "--json"]).is_ok());
        assert!(parse(&["sql", "select 1", "--limit", "5"]).is_ok());
        assert!(parse(&["prune", "--before", "30d"]).is_ok());
        // A time or a cursor that is none is refused before anything is sent.
        for refused in [
            &["--since", "yesterday"][..],
            &["--until", "5 minutes"],
            &["--after", "later"],
            &["prune", "--before", "lately"],
        ] {
            assert!(parse(refused).is_err(), "{refused:?}");
        }
        let since = parse(&["--since", "2h"]).unwrap();
        assert_eq!(since.log.list.since, Some(ActivityBound::Ago(7200)));
    }
}
