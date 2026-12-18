//! `bot log`: read what botd did, step by step, from the server's activity
//! log. The server answers as the caller: you read everything, and an agent
//! that runs `bot log` reads only the steps of its own session.

use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::process::ExitCode;
use std::time::Duration;

use botd_client::protocol::{
    ActivityAnswer, ActivityFilter, ActivityOrder, ActivityPhase, ActivityQuery, ActivityRow,
    SpanRow,
};
use botd_client::{Client, CommandError};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::Value;

use crate::session::{Failed, fail, run};

/// How long `-f` waits between questions.
const POLL: Duration = Duration::from_secs(1);

/// How far back each question of `-f` looks. Steps reach the database a
/// moment after they are stamped, so a step can appear in the log after a
/// newer one; this window catches it, and the ids already printed keep it
/// from printing twice.
const WINDOW: &str = "30s";

/// How many ids `-f` remembers, oldest dropped first. A window of steps is
/// far fewer.
const REMEMBERED: usize = 50_000;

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
        before: String,
    },
}

/// What to list. Every filter given must hold.
#[derive(Args)]
struct List {
    /// Only this bot's steps.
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
    since: Option<String>,
    /// Only steps up to a duration ago, a date or an RFC 3339 instant.
    #[arg(long, value_name = "WHEN", conflicts_with = "follow")]
    until: Option<String>,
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
    after: Option<String>,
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

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Order {
    /// Oldest first, from the oldest step.
    Asc,
    /// Newest first, from the newest step.
    Desc,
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

async fn list(client: &Client, args: List) -> Result<(), Failed> {
    if args.follow {
        return follow(client, &args).await;
    }
    // With no order, the newest steps are what is wanted, and they read
    // oldest first, as a log does.
    let newest_first = args.order != Some(Order::Asc);
    let reversed = args.order.is_none();
    let mut filter = filter_of(&args);
    filter.order = if newest_first {
        ActivityOrder::Desc
    } else {
        ActivityOrder::Asc
    };
    filter.after = args.after.clone();
    let (answer, next) = match ask(client, ActivityQuery::Filter(Box::new(filter))).await? {
        ActivityAnswer::Rows { mut rows, next } => {
            if reversed {
                rows.reverse();
            }
            let empty = rows.is_empty();
            print_rows(&rows, args.json)?;
            (!empty, next)
        }
        ActivityAnswer::Spans { mut spans, next } => {
            if reversed {
                spans.reverse();
            }
            let empty = spans.is_empty();
            print_spans(&spans, args.json)?;
            (!empty, next)
        }
        other => return Err(fail(format!("the server answered with {other:?}"))),
    };
    if !answer {
        eprintln!("no steps match");
    }
    if let Some(cursor) = next {
        let toward = if newest_first { "older" } else { "newer" };
        let order = match args.order {
            Some(Order::Asc) => " --order asc",
            Some(Order::Desc) => " --order desc",
            None => "",
        };
        eprintln!("{toward} steps follow: add --after '{cursor}'{order}");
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
        limit: Some(u32::from(args.limit)),
        after: None,
        spans: args.spans.all,
        open: args.spans.open,
    }
}

/// The last steps, then every new one. It asks again each [`POLL`] for the
/// steps of the last [`WINDOW`], and prints those it has not printed. It
/// asks and does not subscribe: a subscription carries events, and the
/// server has no stream of steps.
///
/// The steps already in that window when it starts are remembered before
/// the last ones are printed, so a step is printed once: as one of the last
/// ones, or as a new one, or never when it is older than the last ones.
async fn follow(client: &Client, args: &List) -> Result<(), Failed> {
    let mut seen = Seen::default();
    let mut window = filter_of(args);
    window.order = ActivityOrder::Asc;
    window.since = Some(WINDOW.to_owned());
    window.limit = Some(PAGE);
    for row in window_rows(client, &window).await? {
        seen.add(&row.id);
    }
    let mut last = filter_of(args);
    last.order = ActivityOrder::Desc;
    let ActivityAnswer::Rows { mut rows, .. } =
        ask(client, ActivityQuery::Filter(Box::new(last))).await?
    else {
        return Err(fail("the server did not answer with steps"));
    };
    rows.reverse();
    for row in &rows {
        seen.add(&row.id);
    }
    print_rows(&rows, args.json)?;
    loop {
        tokio::time::sleep(POLL).await;
        let fresh: Vec<ActivityRow> = match window_rows(client, &window).await {
            Ok(rows) => rows.into_iter().filter(|r| seen.add(&r.id)).collect(),
            // The client reconnects by itself; a read is safe to repeat.
            Err(Failed(_)) if !client_up(client) => continue,
            Err(failed) => return Err(failed),
        };
        print_rows(&fresh, args.json)?;
    }
}

/// Every step the filter matches, a page at a time.
async fn window_rows(client: &Client, window: &ActivityFilter) -> Result<Vec<ActivityRow>, Failed> {
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let mut page = window.clone();
        page.after = after.take();
        let ActivityAnswer::Rows { rows, next } =
            ask(client, ActivityQuery::Filter(Box::new(page))).await?
        else {
            return Err(fail("the server did not answer with steps"));
        };
        all.extend(rows);
        match next {
            Some(cursor) => after = Some(cursor),
            None => return Ok(all),
        }
    }
}

/// Whether the client holds a connection now.
fn client_up(client: &Client) -> bool {
    matches!(
        *client.status().borrow(),
        botd_client::Status::Connected { .. }
    )
}

/// The ids `-f` printed, so a step in two answers prints once.
#[derive(Default)]
struct Seen {
    ids: HashSet<String>,
    order: VecDeque<String>,
}

impl Seen {
    /// Remembers `id`, and says whether it is new.
    fn add(&mut self, id: &str) -> bool {
        if !self.ids.insert(id.to_owned()) {
            return false;
        }
        self.order.push_back(id.to_owned());
        if self.order.len() > REMEMBERED
            && let Some(old) = self.order.pop_front()
        {
            self.ids.remove(&old);
        }
        true
    }
}

async fn show(client: &Client, id: String, json: bool) -> Result<(), Failed> {
    match ask(client, ActivityQuery::Show { id }).await? {
        ActivityAnswer::Row { row } if json => put(&to_json(&*row)?),
        ActivityAnswer::Span { span } if json => put(&to_json(&*span)?),
        ActivityAnswer::Row { row } => put(&shown_row(&row)),
        ActivityAnswer::Span { span } => put(&shown_span(&span)),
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

async fn prune(client: &Client, before: String) -> Result<(), Failed> {
    let steps = client.prune_activity(before.clone()).await.map_err(fail)?;
    eprintln!("pruned {steps} steps recorded before {before}");
    Ok(())
}

async fn ask(client: &Client, query: ActivityQuery) -> Result<ActivityAnswer, Failed> {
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

fn print_rows(rows: &[ActivityRow], json: bool) -> Result<(), Failed> {
    for row in rows {
        put(&if json { to_json(row)? } else { row_line(row) })?;
    }
    Ok(())
}

fn print_spans(spans: &[SpanRow], json: bool) -> Result<(), Failed> {
    for span in spans {
        put(&if json {
            to_json(span)?
        } else {
            span_line(span)
        })?;
    }
    Ok(())
}

/// One line for a step: its short id, the time, a mark for the start or the
/// end of a span, the kind, whose it is, and what it says.
fn row_line(row: &ActivityRow) -> String {
    let mark = match row.phase {
        ActivityPhase::Start => '>',
        ActivityPhase::End => '<',
        ActivityPhase::Point | ActivityPhase::Unknown => ' ',
    };
    format!(
        "{}  {}  {mark} {:<KIND_WIDTH$}  {:<17}  {}",
        short(&row.id),
        clock(&row.at),
        row.kind,
        whose(row.bot.as_deref(), row.thread.as_deref()),
        plain(&row.summary)
    )
}

/// One line for a span: as a step's, with how long it ran in place of the
/// mark.
fn span_line(span: &SpanRow) -> String {
    let ran = match (span.open, span.duration_ms) {
        (false, Some(ms)) => length(ms),
        _ => "open".to_owned(),
    };
    format!(
        "{}  {}  {:<KIND_WIDTH$}  {:<17}  {ran:>8}  {}",
        short(&span.start_id),
        clock(&span.started),
        span.kind,
        whose(span.bot.as_deref(), span.thread.as_deref()),
        plain(&span.summary)
    )
}

/// The bot, then the end of the thread's id, or a dash.
fn whose(bot: Option<&str>, thread: Option<&str>) -> String {
    match (bot, thread) {
        (Some(bot), Some(thread)) => format!("{bot}/{}", short(thread)),
        (Some(bot), None) => bot.to_owned(),
        (None, Some(thread)) => short(thread).to_owned(),
        (None, None) => "-".to_owned(),
    }
}

/// The last eight hex digits of an id, which `bot log show` takes.
fn short(id: &str) -> &str {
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

/// An instant as `2026-06-01 12:00:01.234`, in UTC, from the server's RFC
/// 3339 text. Text of another shape is kept as it is.
fn clock(at: &str) -> String {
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
fn shown_row(row: &ActivityRow) -> String {
    let mut out = Fields::default();
    out.add("id", Some(&row.id));
    out.add("at", Some(&row.at));
    out.add("kind", Some(&row.kind));
    let phase = match row.phase {
        ActivityPhase::Start => Some("start"),
        ActivityPhase::End => Some("end"),
        ActivityPhase::Point | ActivityPhase::Unknown => None,
    };
    out.add("phase", phase);
    out.add("bot", row.bot.as_deref());
    out.add("session", row.session.as_deref());
    out.add("thread", row.thread.as_deref());
    out.add("task", row.task.as_deref());
    out.add("turn", row.turn.as_deref());
    out.add("span", row.span.as_deref());
    out.add("origin", Some(&row.origin.to_string()));
    out.add("summary", Some(&row.summary));
    out.body("body", row.body.as_ref(), row.body_unreadable.as_deref());
    out.0
}

/// A span in full: its fields, then the bodies of its two ends as JSON.
fn shown_span(span: &SpanRow) -> String {
    let mut out = Fields::default();
    out.add("span", Some(&span.span));
    out.add("kind", Some(&span.kind));
    out.add("started", Some(&span.started));
    out.add("ended", span.ended.as_deref());
    let ran = span.duration_ms.map(length);
    out.add("ran", ran.as_deref());
    out.add("bot", span.bot.as_deref());
    out.add("session", span.session.as_deref());
    out.add("thread", span.thread.as_deref());
    out.add("task", span.task.as_deref());
    out.add("turn", span.turn.as_deref());
    out.add("origin", Some(&span.origin.to_string()));
    out.add("summary", Some(&span.summary));
    out.add("start", Some(&span.start_id));
    out.add("end", span.end_id.as_deref());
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
            "id": id, "at": at, "kind": kind, "phase": "point",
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

    #[test]
    fn a_time_reads_to_the_millisecond_in_utc() {
        assert_eq!(
            clock("2026-06-01T12:00:01.234567+00:00"),
            "2026-06-01 12:00:01.234"
        );
        assert_eq!(
            clock("2026-06-01T12:00:01.5+00:00"),
            "2026-06-01 12:00:01.500"
        );
        assert_eq!(clock("2026-06-01T12:00:01Z"), "2026-06-01 12:00:01.000");
        assert_eq!(clock("not a time"), "not a time");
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
        let line = row_line(&row(
            "00000000-0000-8000-8000-0123456789ab",
            "2026-06-01T12:00:01Z",
            "prompt.sent",
            hostile,
        ));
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
        let line = row_line(&step);
        assert!(
            line.starts_with("456789ab  2026-06-01 12:00:01.250  > provider.call"),
            "{line}"
        );
        assert!(line.contains("55555555"), "{line}");
        assert!(line.ends_with("calling the model"), "{line}");

        let span: SpanRow = serde_json::from_value(json!({
            "span": "s", "kind": "model.wait", "origin": {}, "summary": "waiting",
            "started": "2026-06-01T12:00:01Z", "ended": "2026-06-01T12:00:03Z",
            "duration_ms": 2000.0, "open": false,
            "start_id": "00000000-0000-8000-8000-0000000000aa",
        }))
        .unwrap();
        assert!(span_line(&span).contains("2.00s"), "{}", span_line(&span));
        let open = SpanRow {
            open: true,
            duration_ms: None,
            ..span
        };
        assert!(span_line(&open).contains("open"), "{}", span_line(&open));
    }

    #[test]
    fn follow_remembers_an_id_once_and_forgets_the_oldest() {
        let mut seen = Seen::default();
        assert!(seen.add("a"));
        assert!(!seen.add("a"));
        for n in 0..REMEMBERED {
            seen.add(&n.to_string());
        }
        assert_eq!(seen.ids.len(), REMEMBERED);
        assert!(seen.add("a"), "the oldest id was let go");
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
    }
}
