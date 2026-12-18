//! What a request for the activity log asks and what it gets back. The
//! [activity log](../../../docs/log.md) describes the rows.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a `query_activity` request asks for. Its `by` names the form.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum ActivityQuery {
    /// The rows, or with `spans` or `open` the spans, that match.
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
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize, JsonSchema)]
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
    /// Kinds, with `*` for any run of characters. A row matches any one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kind: Vec<String>,
    /// The first instant to match: a duration ago (`30s`, `15m`, `2h`,
    /// `7d`, `1w`), a date, or an RFC 3339 instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The last instant to match, as `since`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    /// Text the summary or the body holds, ignoring case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grep: Option<String>,
    #[serde(default)]
    pub order: ActivityOrder,
    /// What `order` and `after` go by. Absent is the time a step happened.
    #[serde(default, skip_serializing_if = "is_at")]
    pub order_by: ActivityOrderBy,
    /// From 1 to 1000. Default 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The `next` of an earlier answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// One row per span, with its duration, in place of rows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spans: bool,
    /// Only spans that have not ended. Implies `spans`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

/// Which end of a selection an answer starts from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActivityOrder {
    /// Oldest first.
    #[default]
    Asc,
    /// Newest first.
    Desc,
}

/// What a page of the log is ordered and paged by.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActivityOrderBy {
    /// The time a step happened.
    #[default]
    At,
    /// The time its row was written. Rows are written in this order, so
    /// following the log by it misses none, however late a row is written.
    /// It orders rows only, not spans.
    Written,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes the field by reference"
)]
fn is_at(by: &ActivityOrderBy) -> bool {
    *by == ActivityOrderBy::At
}

/// What the activity log holds for a query. Its `answer` names the shape.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum ActivityAnswer {
    Rows {
        rows: Vec<ActivityRow>,
        /// The cursor of the page after this one, absent on the last.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
    },
    Spans {
        spans: Vec<SpanRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<String>,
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
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ActivityPhase {
    Point,
    Start,
    End,
    /// A phase this build does not know, from a newer server.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// One row of the `activity` view: a step, or a domain event whose kind is
/// `event.` and its type.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ActivityRow {
    pub id: String,
    /// RFC 3339, in UTC.
    pub at: String,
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
    /// When the row was written, as `at`. A cursor to read on from this row
    /// when the query goes by `written` is this and the `id`, joined by `|`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub written: Option<String>,
    pub phase: ActivityPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<String>,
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
    pub body_attachment: Option<String>,
    /// Why a body kept in an attachment could not be read back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_unreadable: Option<String>,
}

/// One span: a `start` row paired with its `end` row, if it has one.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SpanRow {
    pub span: String,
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
    pub started: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// How long the span ran, in milliseconds. Absent while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    pub open: bool,
    pub start_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_body: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_attachment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_attachment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_body_unreadable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_body_unreadable: Option<String>,
}
