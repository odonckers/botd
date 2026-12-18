//! Making a question into SQL, with no database in reach.
//!
//! A [`Plan`] holds the statement and its parameters, so a test reads what a
//! question will ask without a server. The question arrives typed: a time is
//! an [`ActivityBound`] and a cursor an [`ActivityCursor`], parsed where they
//! came in, so nothing here reads text for a time.

use botd_domain::{
    ActivityBound, ActivityCursor, ActivityFilter, ActivityOrder, ActivityOrderBy, ActivityQuery,
    DEFAULT_ROWS, MAX_ROWS,
};
use postgres::types::ToSql;

use super::LogError;

/// A question made into SQL.
#[derive(Debug)]
pub(super) enum Plan {
    List(Listing),
    /// One row or span, by the hex digits its id ends with.
    Show {
        id: String,
    },
    Sql {
        statement: String,
        limit: usize,
    },
}

impl Plan {
    pub(super) fn of(query: &ActivityQuery) -> Result<Self, LogError> {
        match query {
            ActivityQuery::Filter(filter) => Listing::of(filter).map(Self::List),
            ActivityQuery::Show { id } => Ok(Self::Show {
                id: normalize_id(id)?,
            }),
            ActivityQuery::Sql { statement, limit } => Ok(Self::Sql {
                statement: statement.clone(),
                limit: row_limit(*limit, MAX_ROWS)?,
            }),
        }
    }
}

/// The two views a filter reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum View {
    Rows,
    Spans,
}

impl View {
    pub(super) const fn table(self) -> &'static str {
        match self {
            Self::Rows => "activity",
            Self::Spans => "spans",
        }
    }

    /// The column a row or a span is found by.
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Rows => "id",
            Self::Spans => "start_id",
        }
    }

    /// The time a row happened, or a span started.
    const fn time(self) -> &'static str {
        match self {
            Self::Rows => "at",
            Self::Spans => "started",
        }
    }

    /// The column an order and a cursor go by. A span has no time it was
    /// written, only the two of the rows it joins.
    fn key(self, by: ActivityOrderBy) -> Result<&'static str, LogError> {
        match (self, by) {
            (_, ActivityOrderBy::At) => Ok(self.time()),
            (Self::Rows, ActivityOrderBy::Written) => Ok("written"),
            (Self::Spans, ActivityOrderBy::Written) => Err(LogError::Invalid(
                "spans cannot be ordered by when they were written".to_owned(),
            )),
        }
    }

    /// The columns `grep` looks in.
    const fn text(self) -> &'static [&'static str] {
        match self {
            Self::Rows => &["summary", "body::text"],
            Self::Spans => &["summary", "start_body::text", "end_body::text"],
        }
    }
}

/// A filter made into SQL.
#[derive(Debug)]
pub(super) struct Listing {
    pub(super) view: View,
    /// The statement from `FROM` on. The columns come from [`super::sql`].
    pub(super) from: String,
    pub(super) params: Params,
    /// How many rows the page holds. The statement asks for one more, to
    /// know whether another page follows.
    pub(super) limit: usize,
    /// What the page's cursor is made of.
    pub(super) by: ActivityOrderBy,
}

impl Listing {
    fn of(filter: &ActivityFilter) -> Result<Self, LogError> {
        let view = if filter.select.is_spans() {
            View::Spans
        } else {
            View::Rows
        };
        let limit = row_limit(filter.limit, DEFAULT_ROWS)?;
        let key = view.key(filter.order_by)?;
        let mut params = Params::default();
        let mut conditions = Vec::new();
        for (column, value) in [
            ("bot", &filter.bot),
            ("session", &filter.session),
            ("thread", &filter.thread),
            ("task", &filter.task),
        ] {
            if let Some(value) = value {
                let n = params.push(Param::Text(value.clone()));
                conditions.push(format!("{column} = ${n}"));
            }
        }
        if let Some(author) = &filter.from {
            let n = params.push(Param::Text(author.to_string()));
            conditions.push(format!("origin->>'author' = ${n}"));
        }
        if !filter.kind.is_empty() {
            let patterns = filter.kind.iter().map(|k| like_pattern(k, true)).collect();
            let n = params.push(Param::Texts(patterns));
            conditions.push(format!("kind LIKE ANY (${n}::text[])"));
        }
        let time = view.time();
        for (bound, op) in [(&filter.since, ">="), (&filter.until, "<=")] {
            if let Some(bound) = bound {
                conditions.push(format!("{time} {op} {}", instant(bound, &mut params)));
            }
        }
        if let Some(text) = &filter.grep {
            let n = params.push(Param::Text(format!("%{}%", like_pattern(text, false))));
            let any: Vec<String> = view
                .text()
                .iter()
                .map(|column| format!("{column} ILIKE ${n}"))
                .collect();
            conditions.push(format!("({})", any.join(" OR ")));
        }
        if filter.select == botd_domain::ActivitySelect::OpenSpans {
            conditions.push("open".to_owned());
        }
        let (order, past) = match filter.order {
            ActivityOrder::Asc => ("ASC", ">"),
            ActivityOrder::Desc => ("DESC", "<"),
        };
        let id = view.id();
        if let Some(ActivityCursor { at, id: after }) = &filter.after {
            let a = params.push(Param::Text(at.to_string()));
            let i = params.push(Param::Text(after.to_string()));
            conditions.push(format!(
                "({key}, {id}) {past} (${a}::text::timestamptz, ${i}::text::uuid)"
            ));
        }
        let wheres = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conditions.join(" AND "))
        };
        let n = params.push(Param::Int(i64::try_from(limit).unwrap_or(i64::MAX) + 1));
        let table = view.table();
        // The order names the table: the columns the answer selects are
        // called `at` and `id` too, and a bare name in `ORDER BY` would sort
        // by those, where no index serves it.
        let from = format!(
            "FROM {table}{wheres} ORDER BY {table}.{key} {order}, {table}.{id} {order} LIMIT ${n}"
        );
        Ok(Self {
            view,
            from,
            params,
            limit,
            by: filter.order_by,
        })
    }
}

/// The parameters of a statement, numbered from 1 in the order they were
/// added.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Params(Vec<Param>);

impl Params {
    /// Adds a parameter and returns its number.
    pub(super) fn push(&mut self, param: Param) -> usize {
        self.0.push(param);
        self.0.len()
    }

    pub(super) fn refs(&self) -> Vec<&(dyn ToSql + Sync)> {
        self.0.iter().map(Param::as_sql).collect()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Param {
    Text(String),
    Texts(Vec<String>),
    Float(f64),
    Int(i64),
}

impl Param {
    fn as_sql(&self) -> &(dyn ToSql + Sync) {
        match self {
            Self::Text(v) => v,
            Self::Texts(v) => v,
            Self::Float(v) => v,
            Self::Int(v) => v,
        }
    }
}

/// The SQL for an instant, adding its parameter.
#[expect(
    clippy::cast_precision_loss,
    reason = "a duration of seconds is far below the 2^53 a float holds exactly"
)]
pub(super) fn instant(bound: &ActivityBound, params: &mut Params) -> String {
    match bound {
        ActivityBound::Ago(seconds) => {
            let n = params.push(Param::Float(*seconds as f64));
            format!("now() - make_interval(secs => ${n}::float8)")
        }
        ActivityBound::At(time) => {
            let n = params.push(Param::Text(time.to_string()));
            format!("${n}::text::timestamptz")
        }
    }
}

/// A limit from 1 to [`MAX_ROWS`], `default` when absent.
fn row_limit(given: Option<u32>, default: u32) -> Result<usize, LogError> {
    match given.unwrap_or(default) {
        limit @ 1..=MAX_ROWS => Ok(limit as usize),
        limit => Err(LogError::Invalid(format!(
            "the limit is from 1 to {MAX_ROWS} rows, not {limit}"
        ))),
    }
}

/// A LIKE pattern for text that matches itself, `*` excepted when `stars`
/// makes it match any run of characters.
fn like_pattern(text: &str, stars: bool) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for c in text.chars() {
        match c {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '*' if stars => out.push('%'),
            c => out.push(c),
        }
    }
    out
}

/// An id as the hex digits that name it, at least eight.
fn normalize_id(id: &str) -> Result<String, LogError> {
    let hex: String = id
        .trim()
        .chars()
        .filter(|c| *c != '-')
        .collect::<String>()
        .to_ascii_lowercase();
    if (8..=32).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(hex)
    } else {
        Err(LogError::Invalid(format!(
            "`{id}` is not an id: give at least eight hex digits of a row's or a span's id"
        )))
    }
}

#[cfg(test)]
mod tests {
    use botd_domain::{ActivitySelect, ActivityTime};
    use uuid::Uuid;

    use super::*;

    fn list(filter: ActivityFilter) -> Listing {
        match Plan::of(&ActivityQuery::Filter(Box::new(filter))) {
            Ok(Plan::List(listing)) => listing,
            other => panic!("not a listing: {other:?}"),
        }
    }

    fn refused(filter: ActivityFilter) -> String {
        match Plan::of(&ActivityQuery::Filter(Box::new(filter))) {
            Err(LogError::Invalid(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn a_filter_with_nothing_in_it_reads_the_oldest_hundred_rows() {
        let listing = list(ActivityFilter::default());
        assert_eq!(
            listing.from,
            "FROM activity ORDER BY activity.at ASC, activity.id ASC LIMIT $1"
        );
        assert_eq!(listing.params, Params(vec![Param::Int(101)]));
        assert_eq!(listing.limit, 100);
        assert_eq!(listing.view, View::Rows);
    }

    #[test]
    fn each_field_adds_a_condition_and_a_parameter_in_order() {
        let listing = list(ActivityFilter {
            bot: Some("alice".into()),
            session: Some("s1".into()),
            thread: Some("t1".into()),
            task: Some("k1".into()),
            kind: vec!["tool.*".into(), "turn".into()],
            grep: Some("50%".into()),
            limit: Some(5),
            ..ActivityFilter::default()
        });
        assert_eq!(
            listing.from,
            "FROM activity WHERE bot = $1 AND session = $2 AND thread = $3 AND task = $4 \
             AND kind LIKE ANY ($5::text[]) AND (summary ILIKE $6 OR body::text ILIKE $6) \
             ORDER BY activity.at ASC, activity.id ASC LIMIT $7"
        );
        assert_eq!(
            listing.params,
            Params(vec![
                Param::Text("alice".into()),
                Param::Text("s1".into()),
                Param::Text("t1".into()),
                Param::Text("k1".into()),
                Param::Texts(vec!["tool.%".into(), "turn".into()]),
                Param::Text("%50\\%%".into()),
                Param::Int(6),
            ])
        );
    }

    #[test]
    fn from_asks_for_the_author_the_daemon_wrote() {
        let listing = list(ActivityFilter {
            from: Some("owen@home-mac".parse().unwrap()),
            ..ActivityFilter::default()
        });
        assert_eq!(
            listing.from,
            "FROM activity WHERE origin->>'author' = $1 \
             ORDER BY activity.at ASC, activity.id ASC LIMIT $2"
        );
        assert_eq!(
            listing.params,
            Params(vec![Param::Text("owen@home-mac".into()), Param::Int(101)])
        );
    }

    #[test]
    fn a_duration_is_a_time_ago_and_a_date_is_an_instant() {
        let listing = list(ActivityFilter {
            since: Some(ActivityBound::Ago(90)),
            until: Some(ActivityBound::At(
                ActivityTime::parse("2026-12-18").unwrap(),
            )),
            ..ActivityFilter::default()
        });
        assert!(listing.from.contains(
            "WHERE at >= now() - make_interval(secs => $1::float8) AND at <= $2::text::timestamptz"
        ));
        assert_eq!(
            listing.params,
            Params(vec![
                Param::Float(90.0),
                Param::Text("2026-12-18".into()),
                Param::Int(101),
            ])
        );
    }

    #[test]
    fn a_span_filter_goes_by_the_time_the_span_started() {
        let listing = list(ActivityFilter {
            select: ActivitySelect::OpenSpans,
            since: Some(ActivityBound::Ago(60)),
            ..ActivityFilter::default()
        });
        assert_eq!(listing.view, View::Spans);
        assert_eq!(
            listing.from,
            "FROM spans WHERE started >= now() - make_interval(secs => $1::float8) AND open \
             ORDER BY spans.started ASC, spans.start_id ASC LIMIT $2"
        );
    }

    #[test]
    fn a_cursor_continues_past_its_row_in_the_direction_of_the_order() {
        let after = ActivityCursor {
            at: ActivityTime::parse("2026-06-01T10:00:01.123456Z").unwrap(),
            id: Uuid::from_u128(7),
        };
        let listing = list(ActivityFilter {
            order: ActivityOrder::Desc,
            order_by: ActivityOrderBy::Written,
            after: Some(after.clone()),
            ..ActivityFilter::default()
        });
        assert_eq!(
            listing.from,
            "FROM activity WHERE (written, id) < ($1::text::timestamptz, $2::text::uuid) \
             ORDER BY activity.written DESC, activity.id DESC LIMIT $3"
        );
        assert_eq!(listing.by, ActivityOrderBy::Written);
        assert_eq!(
            listing.params.0[..2],
            [
                Param::Text(after.at.to_string()),
                Param::Text(after.id.to_string())
            ]
        );
    }

    #[test]
    fn a_limit_is_from_one_to_the_most_an_answer_holds() {
        for bad in [0, MAX_ROWS + 1] {
            let why = refused(ActivityFilter {
                limit: Some(bad),
                ..ActivityFilter::default()
            });
            assert!(why.contains("from 1 to 1000"), "{why}");
        }
        assert_eq!(
            list(ActivityFilter {
                limit: Some(MAX_ROWS),
                ..ActivityFilter::default()
            })
            .limit,
            1000
        );
        let sql = |limit| {
            Plan::of(&ActivityQuery::Sql {
                statement: "select 1".into(),
                limit,
            })
        };
        assert!(matches!(sql(None), Ok(Plan::Sql { limit: 1000, .. })));
        assert!(matches!(sql(Some(0)), Err(LogError::Invalid(_))));
        assert!(matches!(sql(Some(1001)), Err(LogError::Invalid(_))));
    }

    #[test]
    fn spans_cannot_be_followed_by_when_they_were_written() {
        let why = refused(ActivityFilter {
            select: ActivitySelect::Spans,
            order_by: ActivityOrderBy::Written,
            ..ActivityFilter::default()
        });
        assert!(why.contains("spans cannot be ordered"), "{why}");
    }

    #[test]
    fn a_like_pattern_matches_the_text_it_was_made_from() {
        assert_eq!(like_pattern("tool.*", true), "tool.%");
        assert_eq!(like_pattern("100%_done\\", false), "100\\%\\_done\\\\");
        assert_eq!(like_pattern("a*b", false), "a*b");
    }

    #[test]
    fn an_id_is_hex_of_at_least_eight_digits() {
        assert_eq!(normalize_id("3F2A9C01").ok().as_deref(), Some("3f2a9c01"));
        assert_eq!(
            normalize_id("018f0000-0000-7000-8000-000000000001")
                .ok()
                .as_deref(),
            Some("018f0000000070008000000000000001")
        );
        assert!(normalize_id("3f2a9c0").is_err());
        assert!(normalize_id("3f2a9c0g1").is_err());
        assert!(normalize_id(&"a".repeat(33)).is_err());
    }
}
