//! The columns of the two views, and running a plan.
//!
//! One list of columns names what a row of each view holds, and one decoder
//! reads it back as the domain's types, so the store hands the engine rows
//! with the right types and nothing is patched in after. A bot's body that
//! is too large for its row stays a hash here: the engine reads the file.

use botd_domain::{ActivityAnswer, ActivityPhase, ActivityRow, ActivityTime, ContentHash, SpanRow};
use postgres::Transaction;
use postgres::error::SqlState;
use postgres::fallible_iterator::FallibleIterator as _;
use serde_json::Value;
use uuid::Uuid;

use super::plan::{Listing, Plan, View};
use super::{LogError, MAX_ANSWER_BYTES};
use crate::codec::params;
use crate::error::StoreError;

/// Runs `plan` in `tx`.
pub(super) fn run(tx: &mut Transaction<'_>, plan: &Plan) -> Result<ActivityAnswer, LogError> {
    match plan {
        Plan::List(listing) => run_list(tx, listing),
        Plan::Show { id } => run_show(tx, id),
        Plan::Sql { statement, limit } => run_sql(tx, statement, *limit),
    }
}

// ---- The columns ------------------------------------------------------------

/// How much of a row a question selects. A listing leaves the bodies out,
/// which can be large; a row shown in full has them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Detail {
    Listing,
    Full,
}

/// An instant as the text [`ActivityTime`] reads: UTC, to the microsecond.
fn instant(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")
}

/// What a column holds, or null where the listing leaves it out.
fn body(detail: Detail, column: &str) -> String {
    match detail {
        Detail::Full => format!("{column}::text"),
        Detail::Listing => "NULL::text".to_owned(),
    }
}

/// The columns of the `activity` view that [`decode_row`] reads.
fn activity_columns(detail: Detail) -> String {
    let attachment = match detail {
        Detail::Full => "body_attachment",
        Detail::Listing => "NULL::text",
    };
    format!(
        "id::text AS id, {at} AS at, {written} AS written, bot, session, thread, task, turn, \
         kind, phase, span::text AS span, origin::text AS origin, summary, \
         (body IS NOT NULL OR body_attachment IS NOT NULL) AS has_body, \
         {body} AS body, {attachment} AS body_attachment",
        at = instant("at"),
        written = instant("written"),
        body = body(detail, "body"),
    )
}

/// The columns of the `spans` view that [`decode_span`] reads.
fn span_columns(detail: Detail) -> String {
    let attachment = |column| match detail {
        Detail::Full => column,
        Detail::Listing => "NULL::text",
    };
    format!(
        "span::text AS span, kind, bot, session, thread, task, turn, origin::text AS origin, \
         summary, {started} AS started, {ended} AS ended, \
         (extract(epoch FROM duration) * 1000)::float8 AS duration_ms, open, \
         start_id::text AS start_id, end_id::text AS end_id, \
         {start_body} AS start_body, {end_body} AS end_body, \
         {start_attachment} AS start_attachment, {end_attachment} AS end_attachment",
        started = instant("started"),
        ended = instant("ended"),
        start_body = body(detail, "start_body"),
        end_body = body(detail, "end_body"),
        start_attachment = attachment("start_attachment"),
        end_attachment = attachment("end_attachment"),
    )
}

// ---- Decoding ---------------------------------------------------------------

/// The columns of one row, read by name.
struct Columns<'a>(&'a postgres::Row);

impl Columns<'_> {
    fn text(&self, name: &str) -> Result<String, LogError> {
        Ok(self.0.try_get(name)?)
    }

    fn opt(&self, name: &str) -> Result<Option<String>, LogError> {
        Ok(self.0.try_get(name)?)
    }

    fn uuid(&self, name: &str) -> Result<Uuid, LogError> {
        parse(name, &self.text(name)?)
    }

    fn opt_uuid(&self, name: &str) -> Result<Option<Uuid>, LogError> {
        self.opt(name)?.map(|text| parse(name, &text)).transpose()
    }

    fn time(&self, name: &str) -> Result<ActivityTime, LogError> {
        let text = self.text(name)?;
        ActivityTime::parse(&text).map_err(|e| unreadable(name, e))
    }

    fn opt_time(&self, name: &str) -> Result<Option<ActivityTime>, LogError> {
        self.opt(name)?
            .map(|text| ActivityTime::parse(&text).map_err(|e| unreadable(name, e)))
            .transpose()
    }

    fn json(&self, name: &str) -> Result<Value, LogError> {
        let text = self.text(name)?;
        serde_json::from_str(&text).map_err(|e| StoreError::from(e).into())
    }

    fn opt_json(&self, name: &str) -> Result<Option<Value>, LogError> {
        self.opt(name)?
            .map(|text| serde_json::from_str(&text).map_err(|e| StoreError::from(e).into()))
            .transpose()
    }

    fn hash(&self, name: &str) -> Result<Option<ContentHash>, LogError> {
        self.opt(name)?.map(|text| parse(name, &text)).transpose()
    }
}

fn parse<T: std::str::FromStr>(name: &str, text: &str) -> Result<T, LogError>
where
    T::Err: std::fmt::Display,
{
    text.parse().map_err(|e| unreadable(name, e))
}

fn unreadable(name: &str, why: impl std::fmt::Display) -> LogError {
    StoreError::other(format!(
        "the `{name}` of a row of the log is unreadable: {why}"
    ))
    .into()
}

fn decode_row(row: &postgres::Row) -> Result<ActivityRow, LogError> {
    let c = Columns(row);
    Ok(ActivityRow {
        id: c.uuid("id")?,
        at: c.time("at")?,
        written: c.time("written")?,
        bot: c.opt("bot")?,
        session: c.opt("session")?,
        thread: c.opt("thread")?,
        task: c.opt("task")?,
        turn: c.opt("turn")?,
        kind: c.text("kind")?,
        phase: ActivityPhase::from_column(&c.text("phase")?),
        span: c.opt_uuid("span")?,
        origin: c.json("origin")?,
        summary: c.text("summary")?,
        has_body: row.try_get("has_body")?,
        body: c.opt_json("body")?,
        body_attachment: c.hash("body_attachment")?,
        body_unreadable: None,
    })
}

fn decode_span(row: &postgres::Row) -> Result<SpanRow, LogError> {
    let c = Columns(row);
    Ok(SpanRow {
        span: c.uuid("span")?,
        kind: c.text("kind")?,
        bot: c.opt("bot")?,
        session: c.opt("session")?,
        thread: c.opt("thread")?,
        task: c.opt("task")?,
        turn: c.opt("turn")?,
        origin: c.json("origin")?,
        summary: c.text("summary")?,
        started: c.time("started")?,
        ended: c.opt_time("ended")?,
        duration_ms: row.try_get("duration_ms")?,
        open: row.try_get("open")?,
        start_id: c.uuid("start_id")?,
        end_id: c.opt_uuid("end_id")?,
        start_body: c.opt_json("start_body")?,
        end_body: c.opt_json("end_body")?,
        start_attachment: c.hash("start_attachment")?,
        end_attachment: c.hash("end_attachment")?,
        start_body_unreadable: None,
        end_body_unreadable: None,
    })
}

// ---- Running ----------------------------------------------------------------

fn run_list(tx: &mut Transaction<'_>, listing: &Listing) -> Result<ActivityAnswer, LogError> {
    let columns = match listing.view {
        View::Rows => activity_columns(Detail::Listing),
        View::Spans => span_columns(Detail::Listing),
    };
    let found = tx
        .query(
            &format!("SELECT {columns} {}", listing.from),
            &listing.params.refs(),
        )
        .map_err(|e| classify(e, ""))?;
    let more = found.len() > listing.limit;
    let page = &found[..found.len().min(listing.limit)];
    Ok(match listing.view {
        View::Rows => {
            let rows = page.iter().map(decode_row).collect::<Result<Vec<_>, _>>()?;
            let next = rows
                .last()
                .filter(|_| more)
                .map(|row| row.cursor(listing.by));
            ActivityAnswer::Rows { rows, next }
        }
        View::Spans => {
            let spans = page
                .iter()
                .map(decode_span)
                .collect::<Result<Vec<_>, _>>()?;
            let next = spans.last().filter(|_| more).map(SpanRow::cursor);
            ActivityAnswer::Spans { spans, next }
        }
    })
}

/// The row whose id is, or ends with, `id`, else the span.
fn run_show(tx: &mut Transaction<'_>, id: &str) -> Result<ActivityAnswer, LogError> {
    let matches = |column: &str| {
        if id.len() == 32 {
            format!("replace({column}::text, '-', '') = $1")
        } else {
            format!("replace({column}::text, '-', '') LIKE '%' || $1")
        }
    };
    let rows = tx
        .query(
            &format!(
                "SELECT {} FROM activity WHERE {} LIMIT 2",
                activity_columns(Detail::Full),
                matches("id")
            ),
            params![id],
        )
        .map_err(|e| classify(e, ""))?;
    let spans = if rows.is_empty() {
        tx.query(
            &format!(
                "SELECT {} FROM spans WHERE {} LIMIT 2",
                span_columns(Detail::Full),
                matches("span")
            ),
            params![id],
        )
        .map_err(|e| classify(e, ""))?
    } else {
        Vec::new()
    };
    match (rows.as_slice(), spans.as_slice()) {
        ([row], _) => Ok(ActivityAnswer::Row {
            row: Box::new(decode_row(row)?),
        }),
        ([], [span]) => Ok(ActivityAnswer::Span {
            span: Box::new(decode_span(span)?),
        }),
        ([], []) => Err(LogError::Invalid(format!(
            "no row or span has an id that ends with {id}"
        ))),
        _ => Err(LogError::Invalid(format!(
            "more than one row has an id that ends with {id}; give more of it"
        ))),
    }
}

/// Runs `statement` as the body of a subquery, so that only a query can run
/// and nothing can follow it, and returns its columns by position.
fn run_sql(
    tx: &mut Transaction<'_>,
    statement: &str,
    limit: usize,
) -> Result<ActivityAnswer, LogError> {
    let inner = statement.trim().trim_end_matches(';').trim_end();
    let first = first_keyword(inner);
    // The newline ends a `--` comment that closes the statement, so the
    // parenthesis that follows is never part of it.
    let probe = format!("SELECT * FROM (\n{inner}\n) AS q LIMIT 0");
    let columns: Vec<String> = tx
        .prepare(&probe)
        .map_err(|e| classify(e, &first))?
        .columns()
        .iter()
        .map(|c| c.name().to_owned())
        .collect();
    if columns.is_empty() {
        return Ok(ActivityAnswer::Sql {
            columns,
            rows: Vec::new(),
            truncated: false,
        });
    }
    let aliases: Vec<String> = (1..=columns.len()).map(|i| format!("c{i}")).collect();
    let text = format!(
        "SELECT left(row_to_json(r)::text, {cap}) FROM \
         (SELECT * FROM (\n{inner}\n) AS q({aliases}) LIMIT $1) AS r",
        cap = MAX_ANSWER_BYTES + 1,
        aliases = aliases.join(", "),
    );
    let fetch = i64::try_from(limit + 1).unwrap_or(i64::MAX);
    let mut found = tx
        .query_raw(&text, [fetch])
        .map_err(|e| classify(e, &first))?;
    let mut rows = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    while let Some(row) = found.next().map_err(|e| classify(e, &first))? {
        if rows.len() == limit {
            truncated = true;
            break;
        }
        let object: String = row.try_get(0)?;
        bytes += object.len();
        if bytes > MAX_ANSWER_BYTES {
            return Err(LogError::TooLarge);
        }
        let Value::Object(mut object) = serde_json::from_str(&object).map_err(StoreError::from)?
        else {
            return Err(StoreError::other("a row did not come back as an object").into());
        };
        rows.push(
            aliases
                .iter()
                .map(|alias| object.remove(alias).unwrap_or(Value::Null))
                .collect(),
        );
    }
    Ok(ActivityAnswer::Sql {
        columns,
        rows,
        truncated,
    })
}

/// The lowercase word a statement starts with, past spaces, comments and
/// opening parentheses.
fn first_keyword(statement: &str) -> String {
    let mut rest = statement;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '(');
        if let Some(after) = rest.strip_prefix("--") {
            rest = after.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            break;
        }
    }
    rest.chars()
        .take_while(char::is_ascii_alphabetic)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Which of the refusals a failed statement is.
///
/// `first` is the word the user's statement starts with. A statement that is
/// not a query does not parse as the body of a subquery, and that is the one
/// syntax error that says "not read-only" and not "not valid".
pub(super) fn classify(e: postgres::Error, first: &str) -> LogError {
    let Some(db) = e.as_db_error() else {
        return e.into();
    };
    let (code, message) = (db.code(), db.message().to_owned());
    if *code == SqlState::QUERY_CANCELED {
        LogError::TimedOut
    } else if *code == SqlState::READ_ONLY_SQL_TRANSACTION
        || (*code == SqlState::INSUFFICIENT_PRIVILEGE
            && message.starts_with("permission denied to set role"))
        || (*code == SqlState::FEATURE_NOT_SUPPORTED && message.contains("data-modifying"))
    {
        LogError::NotReadOnly(format!("{message}. Nothing ran"))
    } else if *code == SqlState::SYNTAX_ERROR
        && !first.is_empty()
        && !matches!(first, "select" | "with" | "values" | "table")
    {
        LogError::NotReadOnly(format!(
            "`{first}` is not a query. Only select, with, values and table statements run"
        ))
    } else if *code == SqlState::LOCK_NOT_AVAILABLE {
        e.into()
    } else {
        LogError::Invalid(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_word_skips_comments_and_parentheses() {
        assert_eq!(first_keyword("  SELECT 1"), "select");
        assert_eq!(
            first_keyword("-- hi\n(with x as (select 1) select 1)"),
            "with"
        );
        assert_eq!(first_keyword("/* a */ reset role"), "reset");
        assert_eq!(first_keyword(""), "");
    }

    #[test]
    fn a_listing_selects_no_body_and_a_full_row_selects_it() {
        assert!(activity_columns(Detail::Listing).contains("NULL::text AS body,"));
        assert!(activity_columns(Detail::Full).contains("body::text AS body,"));
        assert!(span_columns(Detail::Listing).contains("NULL::text AS start_body"));
        assert!(span_columns(Detail::Full).contains("start_body::text AS start_body"));
        for detail in [Detail::Listing, Detail::Full] {
            assert!(activity_columns(detail).contains("AS has_body"));
        }
    }
}
