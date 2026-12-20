//! The words of the activity log: how a question is put, and what an answer
//! holds.
//!
//! One definition serves the store that reads the log, the engine, the
//! server, the wire protocol and `botd log`. A time, a cursor and a kind are
//! checked where they come in, from the command line or off the wire, so
//! everything past that holds a value that is valid, never text that might
//! not be. [`botd log`](../../../docs/commands.md#botd-log) describes the rows.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::id::ContentHash;

/// The most rows an answer holds, whatever the question asks for.
pub const MAX_ROWS: u32 = 1000;

/// How many rows a filter returns when it names no limit.
pub const DEFAULT_ROWS: u32 = 100;

// ---- Kinds of step ------------------------------------------------------------

/// Lists the kinds of step once, and makes of the list the enum, its text and
/// every kind there is.
macro_rules! step_kinds {
    ($($(#[$doc:meta])* $variant:ident => $text:literal,)*) => {
        /// What a step is, which the `kind` of its row says. The log also
        /// holds a row for each domain event, whose kind is `event.` and the
        /// event's type. That is no kind of step, and the `activity` view
        /// makes it.
        ///
        /// [`botd log`](../../../docs/commands.md#botd-log) lists the kinds, and a
        /// test holds it to this list.
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum StepKind {
            $($(#[$doc])* $variant,)*
        }

        impl StepKind {
            /// Every kind of step.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            /// The dotted text of the kind, as the log stores it.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)*
                }
            }
        }
    };
}

step_kinds! {
    /// A prompt reached the harness.
    PromptSent => "prompt.sent",
    /// A reply from the harness settled.
    ReplyReceived => "reply.received",
    /// A span: the wait for the model after a prompt or an answer.
    ModelWait => "model.wait",
    /// A span: one tool call, from its request to its result.
    ToolCall => "tool.call",
    /// A span: a turn, from start to end.
    Turn => "turn",
    /// A span's start: a request that waits for the user.
    DecisionRaised => "decision.raised",
    /// The end of a decision: the user answered.
    DecisionAnswered => "decision.answered",
    /// The end of a decision: the harness withdrew the request.
    DecisionWithdrawn => "decision.withdrawn",
    /// The end of a decision: the turn ended with the request open.
    DecisionExpired => "decision.expired",
    /// botd opened a harness session.
    SessionStarted => "session.started",
    /// botd closed a harness session.
    SessionStopped => "session.stopped",
    /// A span: a call to prime a bot from the memory server.
    MemoryPrime => "memory.prime",
    /// A span: a call to remember.
    MemoryRemember => "memory.remember",
    /// A span: a call to curate the memories.
    MemoryCurate => "memory.curate",
    /// A bot's turn ran with no soul, because its soul file could not be used.
    BotSoulRefused => "bot.soul_refused",
    /// A turn of a bot was given up on: the memory server refused it, and
    /// asking again would not change that.
    BotRememberDropped => "bot.remember_dropped",
    /// A bot's agent asked to reach another bot, or to write one, and its
    /// `[access]` table did not allow it. The summary says which key would.
    BotAccessRefused => "bot.access_refused",
    /// A setting, a bot's file or a soul was changed, by the person or by a
    /// bot's agent. The body holds what was changed and its diff.
    ConfigChanged => "config.changed",
    /// A command the server did not accept.
    CommandRefused => "command.refused",
    /// A notification reached a front end or a notifier. The body holds the
    /// notification and where it went.
    NotifySent => "notify.sent",
    /// A notifier failed to deliver, or no notifier took a notification.
    NotifyFailed => "notify.failed",
    /// A prune of the steps.
    LogPruned => "log.pruned",
    /// Steps dropped because the database stayed away.
    LogDropped => "log.dropped",
}

impl fmt::Display for StepKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---- Times ------------------------------------------------------------------

/// Text that names no time the log understands.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BadTime(String);

impl fmt::Display for BadTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` is not a time: use a duration such as 30m, 2h or 7d, a date such as \
             2026-12-18, or an RFC 3339 instant",
            self.0
        )
    }
}

impl std::error::Error for BadTime {}

/// An instant: a date, or a date and a time with an offset, as RFC 3339 has
/// it. Whether the date exists is the database's to say.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(feature = "schema", schemars(with = "String"))]
pub struct ActivityTime(String);

impl ActivityTime {
    /// `YYYY-MM-DD`, optionally followed by `T` or a space, `HH:MM`,
    /// optional `:SS` and `.fraction`, and an optional `Z` or `+HH:MM`
    /// offset.
    pub fn parse(text: &str) -> Result<Self, BadTime> {
        if is_instant(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err(BadTime(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ActivityTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for ActivityTime {
    type Err = BadTime;

    fn from_str(text: &str) -> Result<Self, BadTime> {
        Self::parse(text)
    }
}

impl TryFrom<String> for ActivityTime {
    type Error = BadTime;

    fn try_from(text: String) -> Result<Self, BadTime> {
        Self::parse(&text)
    }
}

impl From<ActivityTime> for String {
    fn from(time: ActivityTime) -> Self {
        time.0
    }
}

fn is_instant(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |from: usize, n: usize| {
        b.get(from..from + n)
            .is_some_and(|s| s.iter().all(u8::is_ascii_digit))
    };
    if !(digits(0, 4)
        && b.get(4) == Some(&b'-')
        && digits(5, 2)
        && b.get(7) == Some(&b'-')
        && digits(8, 2))
    {
        return false;
    }
    let mut at = 10;
    if at == b.len() {
        return true;
    }
    let time = matches!(b.get(at), Some(b'T' | b' '))
        && digits(at + 1, 2)
        && b.get(at + 3) == Some(&b':')
        && digits(at + 4, 2);
    if !time {
        return false;
    }
    at += 6;
    if b.get(at) == Some(&b':') {
        if !digits(at + 1, 2) {
            return false;
        }
        at += 3;
        if b.get(at) == Some(&b'.') {
            let fraction = b[at + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if fraction == 0 {
                return false;
            }
            at += 1 + fraction;
        }
    }
    match &b[at..] {
        [] | [b'Z'] => true,
        [b'+' | b'-', rest @ ..] => {
            matches!(rest.len(), 2 | 4 | 5) && rest.iter().all(|c| c.is_ascii_digit() || *c == b':')
        }
        _ => false,
    }
}

/// A point in time a filter names. On the wire and the command line it is
/// text: `30s`, `15m`, `2h`, `7d` or `1w` for a duration ago, a date, or an
/// RFC 3339 instant.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(feature = "schema", schemars(with = "String"))]
pub enum ActivityBound {
    /// This many seconds before now.
    Ago(u64),
    At(ActivityTime),
}

impl ActivityBound {
    pub fn parse(text: &str) -> Result<Self, BadTime> {
        let text = text.trim();
        let (digits, unit) = text.split_at(text.len().saturating_sub(1));
        let unit = match unit {
            "s" => Some(1),
            "m" => Some(60),
            "h" => Some(3600),
            "d" => Some(86_400),
            "w" => Some(604_800),
            _ => None,
        };
        if let Some(unit) = unit
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
        {
            return digits
                .parse::<u64>()
                .ok()
                .and_then(|count| count.checked_mul(unit))
                .map(Self::Ago)
                .ok_or_else(|| BadTime(text.to_owned()));
        }
        ActivityTime::parse(text).map(Self::At)
    }
}

impl fmt::Display for ActivityBound {
    /// A duration in the largest unit that holds it whole, so what
    /// [`parse`](Self::parse) took as `30d` reads back as `30d`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ago(seconds) => {
                let (count, unit) = [(604_800, 'w'), (86_400, 'd'), (3600, 'h'), (60, 'm')]
                    .into_iter()
                    .find(|(size, _)| *seconds != 0 && seconds % size == 0)
                    .map_or((*seconds, 's'), |(size, unit)| (seconds / size, unit));
                write!(f, "{count}{unit}")
            }
            Self::At(time) => time.fmt(f),
        }
    }
}

impl FromStr for ActivityBound {
    type Err = BadTime;

    fn from_str(text: &str) -> Result<Self, BadTime> {
        Self::parse(text)
    }
}

impl TryFrom<String> for ActivityBound {
    type Error = BadTime;

    fn try_from(text: String) -> Result<Self, BadTime> {
        Self::parse(&text)
    }
}

impl From<ActivityBound> for String {
    fn from(bound: ActivityBound) -> Self {
        bound.to_string()
    }
}

// ---- A page ----------------------------------------------------------------

/// Where the page after this one starts: the time and the id of the last row
/// of a page, or of any row, going by the same time. On the wire and the
/// command line it is the two joined by `|`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(feature = "schema", schemars(with = "String"))]
pub struct ActivityCursor {
    pub at: ActivityTime,
    pub id: Uuid,
}

/// Text that is not a cursor an earlier answer gave.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BadCursor(String);

impl fmt::Display for BadCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` is not a cursor from `next`", self.0)
    }
}

impl std::error::Error for BadCursor {}

impl fmt::Display for ActivityCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}|{}", self.at, self.id)
    }
}

impl FromStr for ActivityCursor {
    type Err = BadCursor;

    fn from_str(text: &str) -> Result<Self, BadCursor> {
        let bad = || BadCursor(text.to_owned());
        let (at, id) = text.split_once('|').ok_or_else(bad)?;
        Ok(Self {
            at: ActivityTime::parse(at).map_err(|_| bad())?,
            id: Uuid::parse_str(id).map_err(|_| bad())?,
        })
    }
}

impl TryFrom<String> for ActivityCursor {
    type Error = BadCursor;

    fn try_from(text: String) -> Result<Self, BadCursor> {
        text.parse()
    }
}

impl From<ActivityCursor> for String {
    fn from(cursor: ActivityCursor) -> Self {
        cursor.to_string()
    }
}

// ---- The question -------------------------------------------------------------

/// What a `query_activity` request asks for. Its `by` names the form.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum ActivityQuery {
    /// The rows, or the spans, that match.
    Filter(Box<ActivityFilter>),
    /// One row in full, or one span, by its id or the end of it: at least
    /// eight hex digits.
    Show { id: String },
    /// One read-only SQL statement.
    Sql {
        statement: String,
        /// The most rows in the answer, from 1 to 1000. Default 1000.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
}

/// A filter over the activity log. Every field given must hold.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivityFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// Matches nothing until tasks exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The author of the row's origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<crate::Address>,
    /// Kinds, with `*` for any run of characters. A row matches any one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kind: Vec<String>,
    /// The first instant to match: a duration ago (`30s`, `15m`, `2h`,
    /// `7d`, `1w`), a date, or an RFC 3339 instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<ActivityBound>,
    /// The last instant to match, as `since`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<ActivityBound>,
    /// Text the summary or the body holds, ignoring case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grep: Option<String>,
    #[serde(default)]
    pub order: ActivityOrder,
    /// What `order` and `after` go by. Absent is the time a step happened.
    #[serde(default, skip_serializing_if = "is_default")]
    pub order_by: ActivityOrderBy,
    /// From 1 to 1000. Default 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The `next` of an earlier answer, or the cursor of a row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<ActivityCursor>,
    /// Rows, spans, or only the spans that have not ended.
    #[serde(default, skip_serializing_if = "is_default")]
    pub select: ActivitySelect,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// What a filter selects.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActivitySelect {
    /// One row for each step and event.
    #[default]
    Rows,
    /// One row for each span, with its duration, in place of its two rows.
    Spans,
    /// The spans that have started and not ended.
    OpenSpans,
}

impl ActivitySelect {
    /// Whether the answer is spans.
    pub const fn is_spans(self) -> bool {
        matches!(self, Self::Spans | Self::OpenSpans)
    }
}

/// Which end of a selection an answer starts from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActivityOrder {
    /// Oldest first.
    #[default]
    Asc,
    /// Newest first.
    Desc,
}

/// What a page of the log is ordered and paged by.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActivityOrderBy {
    /// The time a step happened. The order a log is read in.
    #[default]
    At,
    /// The time its row was written. Rows are written in this order, so
    /// following the log by it misses none, however late a row is written.
    /// It orders rows only, not spans.
    Written,
}

// ---- The answer ---------------------------------------------------------------

/// What the activity log holds for a query. Its `answer` names the shape.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum ActivityAnswer {
    Rows {
        rows: Vec<ActivityRow>,
        /// The cursor of the page after this one, absent on the last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<ActivityCursor>,
    },
    Spans {
        spans: Vec<SpanRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<ActivityCursor>,
    },
    /// One row in full.
    Row { row: Box<ActivityRow> },
    /// One span in full.
    Span { span: Box<SpanRow> },
    Sql {
        columns: Vec<String>,
        /// Each row is an array of values in column order.
        rows: Vec<Vec<Value>>,
        /// The statement had more rows than the limit.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        truncated: bool,
    },
}

/// Whether a row is a whole step or one end of a span.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ActivityPhase {
    Point,
    Start,
    End,
    /// A phase this build does not know, from a newer server.
    #[serde(other)]
    #[cfg_attr(feature = "schema", schemars(skip))]
    Unknown,
}

impl ActivityPhase {
    /// The phase a row's `phase` column holds.
    pub fn from_column(text: &str) -> Self {
        match text {
            "point" => Self::Point,
            "start" => Self::Start,
            "end" => Self::End,
            _ => Self::Unknown,
        }
    }
}

/// One row of the `activity` view: a step, or a domain event whose kind is
/// `event.` and its type.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivityRow {
    pub id: Uuid,
    /// RFC 3339, in UTC.
    pub at: ActivityTime,
    /// When the row was written, as `at`. The cursor that continues after a
    /// row, going by `written`, is this and the `id`.
    pub written: ActivityTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    pub kind: String,
    pub phase: ActivityPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<Uuid>,
    /// Who or what caused the step.
    pub origin: Value,
    /// One line.
    pub summary: String,
    /// The row has a body. A listing leaves the body out; `show` has it.
    #[serde(default)]
    pub has_body: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    /// The content hash of the file that holds a body too large for its row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_attachment: Option<ContentHash>,
    /// Why a body kept in an attachment could not be read back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_unreadable: Option<String>,
}

impl ActivityRow {
    /// The cursor that continues the log after this row, going by `by`.
    pub fn cursor(&self, by: ActivityOrderBy) -> ActivityCursor {
        let at = match by {
            ActivityOrderBy::At => &self.at,
            ActivityOrderBy::Written => &self.written,
        };
        ActivityCursor {
            at: at.clone(),
            id: self.id,
        }
    }
}

/// One span: a `start` row paired with its `end` row, if it has one.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SpanRow {
    pub span: Uuid,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    pub origin: Value,
    pub summary: String,
    pub started: ActivityTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<ActivityTime>,
    /// How long the span ran, in milliseconds. Absent while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    pub open: bool,
    pub start_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_attachment: Option<ContentHash>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_attachment: Option<ContentHash>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_body_unreadable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_body_unreadable: Option<String>,
}

impl SpanRow {
    /// The cursor that continues the spans after this one, which go by the
    /// time they started.
    pub fn cursor(&self) -> ActivityCursor {
        ActivityCursor {
            at: self.started.clone(),
            id: self.start_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The kinds in the table under `botd log` in `docs/commands.md` are the
    /// kinds there are.
    #[test]
    fn the_kinds_of_step_are_the_ones_the_docs_list() {
        let page = include_str!("../../../docs/commands.md");
        let table = page
            .split("| Kind | Records |")
            .nth(1)
            .and_then(|rest| rest.split("\n\n").next())
            .expect("a table of kinds");
        let mut documented: Vec<&str> = table
            .lines()
            .filter(|line| line.starts_with("| `"))
            .filter_map(|line| line.split('|').nth(1))
            .flat_map(|cell| cell.split('`').skip(1).step_by(2))
            .filter(|kind| !kind.contains('<'))
            .collect();
        documented.sort_unstable();
        let mut built: Vec<&str> = StepKind::ALL.iter().map(|k| k.as_str()).collect();
        built.sort_unstable();
        assert_eq!(documented, built);
        assert!(
            built.iter().all(|kind| !kind.starts_with("event.")),
            "an event is a row of the view, not a step"
        );
    }

    #[test]
    fn durations_and_dates_are_times() {
        assert_eq!(ActivityBound::parse("90s"), Ok(ActivityBound::Ago(90)));
        assert_eq!(ActivityBound::parse("2h"), Ok(ActivityBound::Ago(7200)));
        assert_eq!(ActivityBound::parse("1w"), Ok(ActivityBound::Ago(604_800)));
        for text in ["45s", "90s", "2h", "30d", "1w", "0s"] {
            let bound = ActivityBound::parse(text).unwrap();
            assert_eq!(bound.to_string(), text, "reads back as it was given");
        }
        assert_eq!(ActivityBound::Ago(90_000).to_string(), "25h");
        for instant in [
            "2026-12-18",
            "2026-12-18T10:30",
            "2026-12-18 10:30:15",
            "2026-12-18T10:30:15.123Z",
            "2026-12-18T10:30:15+02:00",
            "2026-12-18T10:30:15-0500",
        ] {
            assert_eq!(
                ActivityBound::parse(instant),
                Ok(ActivityBound::At(ActivityTime(instant.to_owned()))),
                "{instant}"
            );
        }
        for bad in [
            "",
            "h",
            "-5m",
            "5 minutes",
            "yesterday",
            "2026-12",
            "2026-12-18T10",
            "12/18/2026",
            "99999999999999999999s",
        ] {
            assert!(ActivityBound::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_bound_is_text_on_the_wire_and_a_bad_one_is_refused_there() {
        let filter: ActivityFilter =
            serde_json::from_value(json!({ "since": "30m", "until": "2026-12-18" })).unwrap();
        assert_eq!(filter.since, Some(ActivityBound::Ago(1800)));
        assert_eq!(
            serde_json::to_value(&filter).unwrap(),
            json!({ "since": "30m", "until": "2026-12-18", "order": "asc" })
        );
        let bad = serde_json::from_value::<ActivityFilter>(json!({ "since": "yesterday" }));
        assert!(bad.unwrap_err().to_string().contains("is not a time"));
    }

    #[test]
    fn a_cursor_is_a_time_and_an_id_and_nothing_else() {
        let text = "2026-06-01T10:00:01.123456Z|018f0000-0000-7000-8000-000000000001";
        let cursor: ActivityCursor = text.parse().unwrap();
        assert_eq!(cursor.to_string(), text);
        for bad in [
            "",
            "2026-06-01T10:00:01Z",
            "yesterday|018f0000-0000-7000-8000-000000000001",
            "2026-06-01T10:00:01Z|not-a-uuid",
        ] {
            assert!(bad.parse::<ActivityCursor>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_filter_selects_rows_unless_it_says_otherwise() {
        let default = serde_json::to_value(ActivityFilter::default()).unwrap();
        assert_eq!(default, json!({ "order": "asc" }));
        let open: ActivityFilter =
            serde_json::from_value(json!({ "select": "open_spans" })).unwrap();
        assert!(open.select.is_spans());
        assert!(!ActivitySelect::Rows.is_spans());
    }
}
