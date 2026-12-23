//! Reading the activity log as a role: who sees which rows, what a raw
//! statement cannot do, and the filters, paging and prune.

mod support;

use std::time::Duration;

use botd_domain::{
    ActivityAnswer, ActivityBound, ActivityCursor, ActivityFilter, ActivityOrder, ActivityOrderBy,
    ActivityQuery, ActivitySelect, ThreadId,
};
use botd_store::{Attachments, Durability, LogError, LogReader, Store, Target, Viewer};
use serde_json::{Value, json};
use support::{Session, TestDatabase, count, open};

/// A database with its store migrated, and a reader on it.
struct Log {
    db: TestDatabase,
    session: Session,
    reader: LogReader,
    _store: Store,
    steps: u32,
}

impl Log {
    fn new() -> Self {
        let db = TestDatabase::new();
        let store = open(&db);
        let session = db.session();
        let reader = LogReader::open(db.target()).expect("open the reader");
        Self {
            db,
            session,
            reader,
            _store: store,
            steps: 0,
        }
    }

    /// Inserts a step. `at` is a time on 2026-06-01, `"10:00:01"`.
    fn step(
        &mut self,
        at: &str,
        who: (Option<&str>, Option<&str>),
        kind: &str,
        summary: &str,
    ) -> String {
        self.row(at, who, kind, "point", None, summary, None)
    }

    #[expect(clippy::too_many_arguments, reason = "a step has this many columns")]
    fn row(
        &mut self,
        at: &str,
        (bot, session): (Option<&str>, Option<&str>),
        kind: &str,
        phase: &str,
        span: Option<&str>,
        summary: &str,
        body: Option<&Value>,
    ) -> String {
        self.steps += 1;
        let id = format!("018f0000-0000-7000-8000-{:012x}", self.steps);
        let text = |v: Option<&str>| v.map_or("NULL".to_owned(), |v| format!("'{v}'"));
        let session = session.map(|name| thread_id(name).to_string());
        let session = session.as_deref();
        let body = body.map_or("NULL".to_owned(), |b| format!("'{b}'::jsonb"));
        self.session.execute(&format!(
            "INSERT INTO steps (id, at, bot, session, thread, kind, phase, span, origin, summary, body)
             VALUES ('{id}', '2026-06-01 {at}+00', {}, {}, {}, '{kind}', '{phase}', {}, '\"daemon\"', '{summary}', {body})",
            text(bot),
            text(session),
            text(session),
            span.map_or("NULL".to_owned(), |s| format!("'{s}'")),
        ));
        id
    }

    /// Inserts an event a minute after the steps, a second apart.
    fn event(&self, sequence: u32, thread: &str, kind: &str) {
        let at = 1_780_308_060_000_u64 + u64::from(sequence) * 1000;
        self.session.execute(&format!(
            "INSERT INTO events (sequence, stream, version, command_id, recorded_at, schema_version, type, payload)
             VALUES ({sequence}, 'thread:{}', {sequence}, 'c{sequence}', {at}, 1, '{kind}',
                     '{{\"type\":\"{kind}\",\"turn\":\"t{sequence}\"}}')",
            thread_id(thread)
        ));
    }

    /// The rows or the spans a filter finds, as the JSON they have on the wire.
    fn rows(&mut self, viewer: &Viewer, filter: ActivityFilter) -> Vec<Value> {
        let found = match self.reader.query(viewer, &ask(filter)).expect("query") {
            ActivityAnswer::Rows { rows, .. } => json(&rows),
            ActivityAnswer::Spans { spans, .. } => json(&spans),
            other => panic!("not rows: {other:?}"),
        };
        found.as_array().expect("a list").clone()
    }

    fn kinds(&mut self, viewer: &Viewer, filter: ActivityFilter) -> Vec<String> {
        self.rows(viewer, filter)
            .iter()
            .map(|row| row["kind"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    fn sql(&mut self, viewer: &Viewer, statement: &str) -> Result<Vec<Vec<Value>>, LogError> {
        let query = ActivityQuery::Sql {
            statement: statement.to_owned(),
            limit: None,
        };
        match self.reader.query(viewer, &query)? {
            ActivityAnswer::Sql { rows, .. } => Ok(rows),
            other => panic!("not sql: {other:?}"),
        }
    }
}

fn bot(name: &str, oversees: &[&str]) -> Viewer {
    Viewer::Bot {
        bot: name.to_owned(),
        oversees: oversees.iter().map(|s| (*s).to_owned()).collect(),
    }
}

/// The thread a test calls `name`: the same id each time, as a UUID.
fn thread_id(name: &str) -> ThreadId {
    let mut bytes = [0_u8; 16];
    for (byte, b) in bytes.iter_mut().zip(name.bytes()) {
        *byte = b;
    }
    ThreadId::from_u128(u128::from_be_bytes(bytes))
}

fn session(name: &str) -> Viewer {
    Viewer::Session(thread_id(name))
}

/// The cursor that continues after `row`, going by its `key`: `at` or `written`.
fn cursor(row: &Value, key: &str) -> ActivityCursor {
    format!(
        "{}|{}",
        row[key].as_str().unwrap(),
        row["id"].as_str().unwrap()
    )
    .parse()
    .expect("a cursor")
}

fn json(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("JSON")
}

fn ask(filter: ActivityFilter) -> ActivityQuery {
    ActivityQuery::Filter(Box::new(filter))
}

fn bound(text: &str) -> ActivityBound {
    text.parse().expect("a time")
}

fn filter() -> ActivityFilter {
    ActivityFilter::default()
}

/// Two bots, and two sessions that belong to no bot, each with steps and events.
fn populated() -> Log {
    let mut log = Log::new();
    log.step(
        "10:00:01",
        (Some("alpha"), Some("a1")),
        "alpha.one",
        "alpha",
    );
    log.step("10:00:02", (Some("beta"), Some("b1")), "beta.one", "beta");
    log.step("10:00:03", (None, Some("s1")), "s1.one", "session one");
    log.step("10:00:04", (None, Some("s2")), "s2.one", "session two");
    log.step(
        "10:00:05",
        (Some("alpha"), Some("a1")),
        "alpha.two",
        "alpha again",
    );
    log.event(1, "a1", "turn_queued");
    log.event(2, "b1", "turn_queued");
    log.event(3, "s1", "turn_queued");
    log.event(4, "s2", "turn_queued");
    log
}

#[test]
fn the_user_reads_every_step_and_event() {
    let mut log = populated();
    let kinds = log.kinds(&Viewer::Admin, filter());
    assert_eq!(kinds.len(), 9, "{kinds:?}");
    assert!(kinds.contains(&"event.turn_queued".to_owned()));
}

#[test]
fn a_bot_reads_only_its_own_rows() {
    let mut log = populated();
    // Its two steps. The events of the thread they are in belong to the
    // session the thread is, which a bot does not hold until bots have threads.
    let alpha = log.kinds(&bot("alpha", &[]), filter());
    assert_eq!(sorted(alpha), ["alpha.one", "alpha.two"]);
    let beta = log.kinds(&bot("beta", &[]), filter());
    assert_eq!(sorted(beta), ["beta.one"]);
    let events = log.rows(
        &bot("beta", &[]),
        ActivityFilter {
            kind: vec!["event.*".into()],
            ..filter()
        },
    );
    assert!(events.is_empty(), "{events:?}");
}

#[test]
fn a_bot_also_reads_the_bots_it_oversees() {
    let mut log = populated();
    let kinds = log.kinds(&bot("beta", &["alpha"]), filter());
    assert_eq!(sorted(kinds), ["alpha.one", "alpha.two", "beta.one"]);
    // The overseen bot gains nothing, and the set can shrink again.
    assert_eq!(log.kinds(&bot("alpha", &[]), filter()).len(), 2);
    assert_eq!(log.kinds(&bot("beta", &[]), filter()).len(), 1);
}

#[test]
fn a_session_reads_only_its_own_rows() {
    let mut log = populated();
    let mut one = log.kinds(&session("s1"), filter());
    one.sort();
    assert_eq!(one, ["event.turn_queued", "s1.one"]);
    let mut two = log.kinds(&session("s2"), filter());
    two.sort();
    assert_eq!(two, ["event.turn_queued", "s2.one"]);
    assert_eq!(
        log.kinds(&session("nobody"), filter()),
        Vec::<String>::new()
    );
}

#[test]
fn a_made_up_bot_gets_a_role_that_cannot_log_in() {
    let mut log = Log::new();
    let call = |bot: &str| format!("SELECT botd_ensure_bot_role('{bot}', '{{}}')");
    let role = log.session.scalar(&call("made-up bot"));
    assert!(role.starts_with("botd_"), "{role}");
    assert_eq!(
        log.session.scalar(&call("made-up bot")),
        role,
        "ensure is idempotent"
    );
    let attributes = log.session.column(&format!(
        "SELECT rolcanlogin::text || rolsuper::text || rolbypassrls::text FROM pg_roles WHERE rolname = '{role}'"
    ));
    assert_eq!(attributes, ["falsefalsefalse"]);
    assert_eq!(
        count(
            &log.session,
            &format!(
                "SELECT count(*) FROM pg_auth_members m JOIN pg_roles r ON r.oid = m.roleid
                 WHERE m.member = '{role}'::regrole AND r.rolname LIKE '%\\_reader'"
            )
        ),
        1,
        "it is a member of the base role"
    );
    // A session's role is another role, and the bot's name is not in it.
    let other = log
        .session
        .scalar("SELECT botd_ensure_session_role('made-up bot')");
    assert_ne!(other, role);
    assert!(!role.contains("made-up"), "{role}");
    // The reader asks for the same role.
    log.step("10:00:01", (Some("made-up bot"), None), "x", "x");
    assert_eq!(log.kinds(&bot("made-up bot", &[]), filter()), ["x"]);
}

#[test]
fn a_reader_cannot_leave_its_role_with_sql() {
    let mut log = populated();
    let alpha = bot("alpha", &[]);
    let beta_role = log
        .session
        .scalar("SELECT botd_ensure_bot_role('beta', '{}')");
    let admin_login = log.session.scalar("SELECT current_user");

    let attempts = [
        "reset role; select * from steps".to_owned(),
        "reset role".to_owned(),
        format!("set role {admin_login}"),
        format!("set role \"{beta_role}\""),
        "set session authorization default".to_owned(),
        format!("select set_config('role', '{admin_login}', false)"),
        format!("select set_config('role', '{beta_role}', false)"),
        format!("select set_config('role', '{beta_role}', true), count(*) from steps"),
        "commit; select * from steps".to_owned(),
        "select 1; commit".to_owned(),
        "begin read write".to_owned(),
        "select set_config('transaction_read_only', 'off', true)".to_owned(),
        "delete from steps".to_owned(),
        "update steps set summary = 'x'".to_owned(),
        "insert into steps select * from steps".to_owned(),
        "truncate steps".to_owned(),
        "drop table steps".to_owned(),
        "with gone as (delete from steps returning *) select * from gone".to_owned(),
        "select * from steps for update".to_owned(),
        "create table t as select 1".to_owned(),
        "grant all on steps to public".to_owned(),
        "copy steps to program 'true'".to_owned(),
        "do $$ begin perform 1; end $$".to_owned(),
    ];
    for attempt in &attempts {
        match log.sql(&alpha, attempt) {
            Err(LogError::NotReadOnly(_) | LogError::Invalid(_)) => {}
            Ok(rows) => {
                // A statement that runs may only have seen alpha's rows, or none.
                let seen: Vec<String> = rows.iter().flatten().map(Value::to_string).collect();
                assert!(
                    !seen
                        .iter()
                        .any(|v| v.contains("beta") || v.contains("session")),
                    "`{attempt}` read another reader's rows: {seen:?}"
                );
            }
            Err(other) => panic!("`{attempt}` failed oddly: {other}"),
        }
    }
    // The refusals that must name the reason.
    for attempt in [
        "reset role; select * from steps".to_owned(),
        format!("set role {admin_login}"),
        "delete from steps".to_owned(),
        "commit; select 1".to_owned(),
        format!("select set_config('role', '{admin_login}', false)"),
        format!("select set_config('role', '{beta_role}', false)"),
    ] {
        let result = log.sql(&alpha, &attempt);
        assert!(
            matches!(result, Err(LogError::NotReadOnly(_))),
            "`{attempt}` was not refused as not read-only: {result:?}"
        );
    }
    // Nothing changed, for the reader or for the next one.
    assert_eq!(count(&log.session, "SELECT count(*) FROM steps"), 5);
    assert_eq!(
        count(
            &log.session,
            "SELECT count(*) FROM pg_auth_members m JOIN pg_roles r ON r.oid = m.member
             WHERE r.rolname = botd_role_tag() || '_log' AND m.set_option"
        ),
        0,
        "no transaction left the login a right to a role"
    );
    let rows = log
        .sql(&alpha, "select distinct bot from steps order by 1")
        .expect("a plain query still runs");
    assert_eq!(rows, [[json!("alpha")]]);
}

#[test]
fn a_reader_sees_through_raw_sql_only_its_own_rows() {
    let mut log = populated();
    let count = |log: &mut Log, who: &Viewer, table: &str| {
        log.sql(who, &format!("select count(*) from {table}"))
            .expect("count")[0][0]
            .as_i64()
            .unwrap_or(-1)
    };
    assert_eq!(count(&mut log, &bot("alpha", &[]), "steps"), 2);
    assert_eq!(count(&mut log, &bot("alpha", &[]), "events"), 0);
    assert_eq!(count(&mut log, &bot("alpha", &["beta"]), "activity"), 3);
    assert_eq!(count(&mut log, &session("s2"), "steps"), 1);
    assert_eq!(count(&mut log, &session("s2"), "events"), 1);
    assert_eq!(count(&mut log, &Viewer::Admin, "steps"), 5);
    // The tables an agent has no business with are closed to it.
    for table in ["meta", "rm_threads", "command_receipts", "pending_effects"] {
        let refused = log.sql(&session("s1"), &format!("select * from {table}"));
        assert!(
            matches!(&refused, Err(LogError::Invalid(why)) if why.contains("permission denied")),
            "{table}: {refused:?}"
        );
    }
    // A session cannot call what the user can.
    let prune = log.sql(&session("s1"), "select botd_prune_steps(now())");
    assert!(matches!(prune, Err(LogError::Invalid(_))), "{prune:?}");
}

#[test]
fn a_statement_that_writes_is_refused_for_the_user_too() {
    let mut log = populated();
    for statement in [
        "delete from steps",
        "update events set type = 'x'",
        "drop table steps",
    ] {
        assert!(
            matches!(
                log.sql(&Viewer::Admin, statement),
                Err(LogError::NotReadOnly(_))
            ),
            "{statement}"
        );
    }
    let hidden = log.sql(&Viewer::Admin, "select 1; select 2");
    assert!(matches!(hidden, Err(LogError::Invalid(_))), "{hidden:?}");
    assert_eq!(count(&log.session, "SELECT count(*) FROM steps"), 5);
}

#[test]
fn a_statement_that_runs_too_long_is_cancelled() {
    let mut log = populated();
    log.reader.set_statement_timeout(300);
    for who in [Viewer::Admin, bot("alpha", &[]), session("s1")] {
        let started = std::time::Instant::now();
        let result = log.sql(&who, "select pg_sleep(30)");
        assert!(
            matches!(result, Err(LogError::TimedOut)),
            "{who:?}: {result:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        // The connection is usable afterwards.
        assert_eq!(log.sql(&who, "select 1").expect("again"), [[json!(1)]]);
    }
}

#[test]
fn a_statement_returns_at_most_its_row_limit() {
    let mut log = populated();
    let query = ActivityQuery::Sql {
        statement: "select n, 'x' as label from generate_series(1, 50) as n".into(),
        limit: Some(10),
    };
    let ActivityAnswer::Sql {
        columns,
        rows,
        truncated,
    } = log.reader.query(&Viewer::Admin, &query).unwrap()
    else {
        panic!("not sql");
    };
    assert_eq!(columns, ["n", "label"]);
    assert_eq!(rows.len(), 10);
    assert!(truncated);
    assert_eq!(rows[9], [json!(10), json!("x")]);
    // The columns are named when no row comes back, and a comment may end it.
    let empty = ActivityQuery::Sql {
        statement: "select id, kind from steps where false -- nothing;".into(),
        limit: None,
    };
    let ActivityAnswer::Sql {
        columns,
        rows,
        truncated,
    } = log.reader.query(&Viewer::Admin, &empty).unwrap()
    else {
        panic!("not sql");
    };
    assert_eq!(
        (columns, rows.len(), truncated),
        (vec!["id".into(), "kind".into()], 0, false)
    );
    let zero = ActivityQuery::Sql {
        statement: "select 1".into(),
        limit: Some(0),
    };
    assert!(matches!(
        log.reader.query(&Viewer::Admin, &zero),
        Err(LogError::Invalid(_))
    ));
}

#[test]
fn filters_narrow_rows() {
    let mut log = populated();
    let by = |log: &mut Log, f: ActivityFilter| log.kinds(&Viewer::Admin, f);
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                bot: Some("beta".into()),
                ..filter()
            }
        ),
        ["beta.one"]
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                session: Some(thread_id("s2").to_string()),
                ..filter()
            }
        ),
        ["s2.one", "event.turn_queued"]
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                thread: Some(thread_id("s1").to_string()),
                ..filter()
            }
        ),
        ["s1.one", "event.turn_queued"]
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                task: Some("t".into()),
                ..filter()
            }
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                kind: vec!["alpha.*".into()],
                ..filter()
            }
        ),
        ["alpha.one", "alpha.two"]
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                kind: vec!["beta.one".into(), "s?.one".into(), "s1.*".into()],
                ..filter()
            }
        ),
        ["beta.one", "s1.one"],
        "an exact kind, `?` is not a wildcard, and any pattern may match"
    );
}

#[test]
fn filters_narrow_rows_by_text_and_time() {
    let mut log = populated();
    let by = |log: &mut Log, f: ActivityFilter| log.kinds(&Viewer::Admin, f);
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                grep: Some("AGAIN".into()),
                ..filter()
            }
        ),
        ["alpha.two"],
        "ignores case"
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                grep: Some("%".into()),
                ..filter()
            }
        ),
        Vec::<String>::new(),
        "a percent sign is not a wildcard"
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                since: Some(bound("2026-06-01T10:00:03Z")),
                until: Some(bound("2026-06-01 10:00:04+00")),
                kind: vec!["s*".into()],
                ..filter()
            }
        ),
        ["s1.one", "s2.one"]
    );
    let long_ago = by(
        &mut log,
        ActivityFilter {
            since: Some(bound("1h")),
            ..filter()
        },
    );
    assert!(
        long_ago.is_empty(),
        "these steps are from 2026-06-01: {long_ago:?}"
    );
    assert_eq!(
        by(
            &mut log,
            ActivityFilter {
                until: Some(bound("1h")),
                kind: vec!["alpha.*".into()],
                ..filter()
            }
        )
        .len(),
        2
    );
}

#[test]
fn a_filter_greps_the_body() {
    let mut log = Log::new();
    log.row(
        "10:00:01",
        (None, Some("s1")),
        "tool.call",
        "point",
        None,
        "cargo",
        Some(&json!({"command": "cargo test --workspace"})),
    );
    log.step(
        "10:00:02",
        (None, Some("s1")),
        "reply.received",
        "nothing here",
    );
    assert_eq!(
        log.kinds(
            &Viewer::Admin,
            ActivityFilter {
                grep: Some("--workspace".into()),
                ..filter()
            }
        ),
        ["tool.call"]
    );
    let rows = log.rows(&Viewer::Admin, filter());
    assert_eq!(rows[0]["has_body"], true);
    assert_eq!(rows[1]["has_body"], false);
    assert!(rows[0].get("body").is_none(), "a listing leaves bodies out");
}

#[test]
fn a_listing_pages_by_cursor_in_either_order() {
    let mut log = Log::new();
    for second in 1..=7 {
        log.step(
            &format!("10:00:0{second}"),
            (None, Some("s1")),
            &format!("k{second}"),
            "x",
        );
    }
    for (order, expected) in [
        (
            ActivityOrder::Asc,
            vec!["k1", "k2", "k3", "k4", "k5", "k6", "k7"],
        ),
        (
            ActivityOrder::Desc,
            vec!["k7", "k6", "k5", "k4", "k3", "k2", "k1"],
        ),
    ] {
        let mut seen = Vec::new();
        let mut after = None;
        let mut pages = 0;
        loop {
            let query = ask(ActivityFilter {
                order,
                limit: Some(3),
                after: after.clone(),
                ..filter()
            });
            let ActivityAnswer::Rows { rows, next } =
                log.reader.query(&Viewer::Admin, &query).unwrap()
            else {
                panic!("not rows");
            };
            assert!(rows.len() <= 3);
            seen.extend(rows.iter().map(|r| r.kind.clone()));
            pages += 1;
            match next {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }
        assert_eq!(
            (seen, pages),
            (expected.iter().map(ToString::to_string).collect(), 3),
            "{order:?}"
        );
    }
    let over = ask(ActivityFilter {
        limit: Some(1001),
        ..filter()
    });
    assert!(matches!(
        log.reader.query(&Viewer::Admin, &over),
        Err(LogError::Invalid(_))
    ));
}

#[test]
fn spans_pair_starts_with_ends_and_open_ones_are_listed() {
    let mut log = Log::new();
    let done = "0190aaaa-0000-7000-8000-000000000001";
    let running = "0190aaaa-0000-7000-8000-000000000002";
    log.row(
        "10:00:01.000",
        (None, Some("s1")),
        "turn",
        "start",
        Some(done),
        "a turn",
        None,
    );
    log.row(
        "10:00:03.500",
        (None, Some("s1")),
        "turn",
        "end",
        Some(done),
        "a turn",
        Some(&json!({"outcome": "ok"})),
    );
    log.row(
        "10:00:04",
        (None, Some("s1")),
        "tool.call",
        "start",
        Some(running),
        "cargo",
        None,
    );
    log.step("10:00:05", (None, Some("s1")), "reply.received", "a point");
    let spans = log.rows(
        &Viewer::Admin,
        ActivityFilter {
            select: ActivitySelect::Spans,
            ..filter()
        },
    );
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0]["kind"], "turn");
    assert_eq!(spans[0]["duration_ms"], 2500.0);
    assert_eq!(spans[0]["open"], false);
    assert_eq!(spans[1]["open"], true);
    assert!(spans[1]["duration_ms"].is_null());
    let open = log.rows(
        &Viewer::Admin,
        ActivityFilter {
            select: ActivitySelect::OpenSpans,
            ..filter()
        },
    );
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["kind"], "tool.call");
    let tools = log.rows(
        &Viewer::Admin,
        ActivityFilter {
            select: ActivitySelect::Spans,
            kind: vec!["tool.*".into()],
            grep: Some("cargo".into()),
            ..filter()
        },
    );
    assert_eq!(tools.len(), 1);
    // A reader sees the spans of its own rows only.
    assert_eq!(
        log.rows(
            &session("s2"),
            ActivityFilter {
                select: ActivitySelect::Spans,
                ..filter()
            }
        ),
        Vec::<Value>::new()
    );
    assert_eq!(
        log.rows(
            &session("s1"),
            ActivityFilter {
                select: ActivitySelect::Spans,
                ..filter()
            }
        )
        .len(),
        2
    );
}

#[test]
fn show_finds_a_row_or_a_span_by_the_end_of_its_id() {
    let mut log = Log::new();
    let id = log.step("10:00:01", (None, Some("s1")), "one", "first");
    log.step("10:00:02", (None, Some("s1")), "two", "second");
    log.event(7, "s1", "turn_queued");
    let span = "0190aaaa-0000-7000-8000-0000feedbeef";
    log.row(
        "10:00:03",
        (None, Some("s1")),
        "turn",
        "start",
        Some(span),
        "a turn",
        Some(&json!({"prompt": "go"})),
    );
    let show = |log: &mut Log, who: &Viewer, id: &str| {
        log.reader
            .query(who, &ActivityQuery::Show { id: id.to_owned() })
    };
    let ActivityAnswer::Row { row } = show(&mut log, &Viewer::Admin, &id).unwrap() else {
        panic!("not a row")
    };
    assert_eq!(json(&row)["summary"], "first");
    let ActivityAnswer::Row { row } = show(&mut log, &Viewer::Admin, &id[28..]).unwrap() else {
        panic!("not a row")
    };
    assert_eq!(row.kind, "one", "the last eight digits");
    let ActivityAnswer::Row { row: event } = show(
        &mut log,
        &Viewer::Admin,
        "00000000-0000-8000-8000-000000000007",
    )
    .unwrap() else {
        panic!("not a row")
    };
    assert_eq!(event.kind, "event.turn_queued");
    assert_eq!(event.body.unwrap()["turn"], "t7");
    let ActivityAnswer::Span { span: found } = show(&mut log, &Viewer::Admin, "feedbeef").unwrap()
    else {
        panic!("not a span")
    };
    assert_eq!(found.start_body, Some(json!({"prompt": "go"})));
    // Eight digits that name two rows, or none.
    for first in ["aaaa", "bbbb"] {
        log.session.execute(&format!(
            "INSERT INTO steps (id, at, session, kind, origin, summary)
             VALUES ('018f0000-0000-7000-8000-{first}11111111', now(), 's9', 'k', '\"daemon\"', 'x')"
        ));
    }
    assert!(
        matches!(show(&mut log, &Viewer::Admin, "11111111"), Err(LogError::Invalid(why)) if why.contains("more than one"))
    );
    assert!(
        matches!(show(&mut log, &Viewer::Admin, "abcdef12"), Err(LogError::Invalid(why)) if why.contains("no row"))
    );
    assert!(matches!(
        show(&mut log, &Viewer::Admin, "abc"),
        Err(LogError::Invalid(_))
    ));
    // Another reader finds nothing of it.
    assert!(
        matches!(show(&mut log, &session("s2"), &id), Err(LogError::Invalid(why)) if why.contains("no row"))
    );
    assert!(matches!(
        show(&mut log, &session("s1"), &id),
        Ok(ActivityAnswer::Row { .. })
    ));
}

#[test]
fn prune_deletes_old_steps_and_never_events() {
    let mut log = Log::new();
    let folder = tempfile::tempdir().unwrap();
    let files = Attachments::open(folder.path()).unwrap();
    log.session.execute(
        "INSERT INTO steps (id, at, session, thread, kind, origin, summary) VALUES
            ('018f0000-0000-7000-8000-0000000000a1', '2020-01-01 00:00:00+00', 's1', 's1', 'old.one', '\"daemon\"', 'old'),
            ('018f0000-0000-7000-8000-0000000000a2', '2021-01-01 00:00:00+00', 's1', 's1', 'old.two', '\"daemon\"', 'old'),
            ('018f0000-0000-7000-8000-0000000000a3', now(), 's1', 's1', 'new.one', '\"daemon\"', 'new')",
    );
    log.event(1, "s1", "turn_queued");
    assert_eq!(count(&log.session, "SELECT count(*) FROM events"), 1);
    assert_eq!(
        log.reader
            .prune(&bound("2020-06-01"), &files)
            .unwrap()
            .steps,
        1
    );
    assert_eq!(
        log.reader
            .prune(&bound("2020-06-01"), &files)
            .unwrap()
            .steps,
        0,
        "a second prune finds nothing"
    );
    assert_eq!(log.reader.prune(&bound("1h"), &files).unwrap().steps, 1);
    assert_eq!(
        log.kinds(&Viewer::Admin, filter()),
        ["event.turn_queued", "new.one"]
    );
    assert_eq!(count(&log.session, "SELECT count(*) FROM events"), 1);
    // The trigger still refuses everything else.
    for statement in [
        "DELETE FROM steps",
        "UPDATE steps SET summary = 'x'",
        "TRUNCATE steps",
        "DELETE FROM events",
        "SELECT set_config('botd.pruning', 'on', false); UPDATE steps SET summary = 'x'",
    ] {
        assert!(log.session.try_execute(statement).is_err(), "{statement}");
    }
    assert_eq!(count(&log.session, "SELECT count(*) FROM steps"), 1);
    // The pruning flag is not left on by a prune.
    assert_ne!(
        log.session
            .scalar("SELECT coalesce(current_setting('botd.pruning', true), '')"),
        "on"
    );
}

#[test]
fn an_agent_cannot_prune() {
    let mut log = populated();
    for who in [bot("alpha", &[]), session("s1")] {
        let result = log.sql(&who, "select botd_prune_steps(now() + interval '1 day')");
        assert!(result.is_err(), "{who:?}");
    }
    assert_eq!(count(&log.session, "SELECT count(*) FROM steps"), 5);
}

#[test]
fn a_database_at_schema_2_gets_the_readers_when_it_is_opened() {
    let db = TestDatabase::new();
    drop(open(&db));
    let direct = db.session();
    direct.execute(support::UNDO_READERS);
    let store = open(&db);
    assert_eq!(
        direct.scalar("SELECT value FROM meta WHERE key = 'schema_version'"),
        botd_store::SCHEMA_VERSION.to_string()
    );
    let mut reader = LogReader::open(db.target()).unwrap();
    direct.execute(&format!(
        "INSERT INTO steps (id, at, session, kind, origin, summary)
         VALUES ('018f0000-0000-7000-8000-000000000001', now(), '{}', 'k', '\"daemon\"', 'x')",
        thread_id("s1")
    ));
    let ActivityAnswer::Rows { rows, .. } = reader
        .query(&session("s1"), &ask(ActivityFilter::default()))
        .unwrap()
    else {
        panic!("not rows");
    };
    assert_eq!(rows.len(), 1);
    drop(store);
}

#[test]
fn without_the_right_to_make_roles_only_the_user_reads() {
    let db = TestDatabase::new();
    // A role that owns the database but cannot make roles.
    let admin = db.target().with_database("postgres");
    let name = format!("botd_limited_{}", uuid::Uuid::new_v4().simple());
    let setup = Session::open(&admin);
    setup.execute(&format!("CREATE ROLE \"{name}\" LOGIN"));
    setup.execute(&format!(
        "ALTER DATABASE \"{}\" OWNER TO \"{name}\"",
        db.target().database()
    ));
    let url = db.url();
    let (_, host) = url.split_once('@').expect("a url with a user");
    let limited = Target::from_url(&format!("postgresql://{name}@{host}"))
        .expect("a url for the limited role");
    let store = Store::open(&limited, Durability::Normal).expect("the owner migrates");
    let mut reader = LogReader::open(&limited).expect("the reader opens without a login");
    let query = ask(ActivityFilter::default());
    assert!(matches!(
        reader.query(&Viewer::Admin, &query),
        Ok(ActivityAnswer::Rows { .. })
    ));
    let refused = reader.query(&session("s1"), &query);
    assert!(
        matches!(&refused, Err(LogError::Unavailable(why)) if why.contains("CREATEROLE")),
        "{refused:?}"
    );
    drop((reader, store));
    drop(db);
    setup.execute(&format!("DROP ROLE \"{name}\""));
}

#[test]
fn the_login_survives_a_reopen_and_keeps_its_password() {
    let log = Log::new();
    let before = log
        .session
        .scalar("SELECT value FROM meta WHERE key = 'log_login_password'");
    let mut reader = LogReader::open(log.db.target()).unwrap();
    let after = log
        .session
        .scalar("SELECT value FROM meta WHERE key = 'log_login_password'");
    assert_eq!(before, after);
    assert_eq!(before.len(), 64);
    let ActivityAnswer::Rows { rows, .. } = reader
        .query(&session("s1"), &ask(ActivityFilter::default()))
        .unwrap()
    else {
        panic!("not rows");
    };
    assert_eq!(rows, Vec::new());
}

/// Every function that takes an advisory lock, in the forms an agent can name.
const ADVISORY_LOCKS: [&str; 8] = [
    "pg_advisory_lock(bigint)",
    "pg_advisory_lock_shared(bigint)",
    "pg_try_advisory_lock(bigint)",
    "pg_try_advisory_lock_shared(bigint)",
    "pg_advisory_xact_lock(bigint)",
    "pg_advisory_xact_lock_shared(bigint)",
    "pg_try_advisory_xact_lock(bigint)",
    "pg_try_advisory_xact_lock_shared(bigint)",
];

#[test]
fn an_agent_cannot_take_an_advisory_lock() {
    let mut log = populated();
    for function in ADVISORY_LOCKS {
        let name = function.trim_end_matches("(bigint)");
        let refused = log.sql(&session("s1"), &format!("select {name}(1)"));
        assert!(
            matches!(&refused, Err(LogError::Invalid(why)) if why.contains("permission denied")),
            "{function}: {refused:?}"
        );
    }
}

/// An agent can hold every lock a role can name, for as long as its
/// statement may run, and not hold a writer up. The migration took away the
/// right to take an advisory lock, so a database where it could not is made
/// here by granting it back: the writers must not depend on the revoke.
#[test]
fn an_agent_holding_locks_does_not_hold_up_a_commit() {
    use botd_domain::{CommandId, ThreadStream};
    use botd_store::WRITE_LOCK_TABLE;
    use std::time::Instant;

    let log = populated();
    let mut store = Store::open(log.db.target(), Durability::Full).unwrap();
    let mut reader = LogReader::open(log.db.target()).unwrap();
    // Every open takes the right away again, so it is given back after.
    for function in ADVISORY_LOCKS {
        log.session
            .execute(&format!("GRANT EXECUTE ON FUNCTION {function} TO PUBLIC"));
    }
    // The write lock as it was before writers locked a table, the key that
    // makes the table, and a few more, each taken in every way.
    let keys = "array[422776693761::bigint, 422776693762, 0, 1, 7]";
    let statement = format!(
        "select count(*)::text, pg_sleep(3)::text from (
             select pg_advisory_xact_lock(k), pg_advisory_xact_lock_shared(k),
                    pg_advisory_lock(k), pg_advisory_lock_shared(k)
             from unnest({keys}) k) held"
    );
    let agent = std::thread::spawn(move || {
        let started = Instant::now();
        let answer = reader.query(
            &session("s1"),
            &ActivityQuery::Sql {
                statement,
                limit: None,
            },
        );
        (started.elapsed(), answer.map(|_| ()), reader)
    });
    std::thread::sleep(Duration::from_millis(700));
    assert!(
        !agent.is_finished(),
        "the agent's statement is still running"
    );

    // A commit and a second open of the database, with the agent holding
    // all of it.
    let started = Instant::now();
    let thread = support::thread_id(1);
    let fresh = ThreadStream::new(thread);
    let decided = fresh.decide(&support::create_thread());
    store
        .commit(fresh, support::batch(CommandId::from_u128(77), 10, decided))
        .expect("the commit was not held up");
    drop(Store::open(log.db.target(), Durability::Full).expect("a second open was not held up"));
    let waited = started.elapsed();
    assert!(
        waited < Duration::from_secs(2),
        "the writers waited {waited:?} for an agent"
    );
    assert!(!agent.is_finished(), "the agent held its locks meanwhile");

    let (elapsed, answer, mut reader) = agent.join().unwrap();
    answer.expect("the agent's statement ran");
    assert!(elapsed >= Duration::from_secs(3), "{elapsed:?}");

    // The session-level locks it took are still held by its connection, and
    // still hold nothing up.
    let held = log
        .session
        .scalar("select count(*)::text from pg_locks where locktype = 'advisory' and granted");
    assert_ne!(held, "0", "the agent's connection holds its session locks");
    let again = ThreadStream::new(support::thread_id(2));
    let decided = again.decide(&support::create_thread());
    store
        .commit(again, support::batch(CommandId::from_u128(78), 20, decided))
        .expect("the commit was not held up by a session lock");
    assert!(reader.query(&session("s1"), &ask(filter())).is_ok());
    log.session.execute(&format!(
        "BEGIN; LOCK TABLE {WRITE_LOCK_TABLE} IN EXCLUSIVE MODE NOWAIT; ROLLBACK"
    ));
}

/// No lock mode of the write lock's table is open to a reader: `LOCK TABLE`
/// needs `SELECT` for `ACCESS SHARE`, which the writers' `EXCLUSIVE` does not
/// wait for, and `INSERT`, `UPDATE`, `DELETE` or `TRUNCATE` for any other.
#[test]
fn a_reader_holds_no_privilege_that_could_lock_the_write_table() {
    use botd_store::WRITE_LOCK_TABLE;

    let mut log = populated();
    for viewer in [session("s1"), bot("alpha", &[])] {
        let has = log
            .sql(
                &viewer,
                &format!(
                    "select has_table_privilege('{WRITE_LOCK_TABLE}', p)::text, p
                     from unnest(array['SELECT', 'INSERT', 'UPDATE', 'DELETE', 'TRUNCATE',
                                       'REFERENCES', 'TRIGGER']) p"
                ),
            )
            .unwrap();
        assert_eq!(has.len(), 7);
        for row in has {
            assert_eq!(row[0], json!("false"), "{viewer:?} may {}", row[1]);
        }
        let read = log.sql(&viewer, &format!("select * from {WRITE_LOCK_TABLE}"));
        assert!(
            matches!(&read, Err(LogError::Invalid(why)) if why.contains("permission denied")),
            "{read:?}"
        );
    }
}

/// Alice oversees bob, and bob oversees carol. Each has a step.
fn chain() -> Log {
    let mut log = Log::new();
    for (n, who) in ["alice", "bob", "carol"].into_iter().enumerate() {
        log.step(
            &format!("10:00:0{}", n + 1),
            (Some(who), None),
            &format!("{who}.one"),
            who,
        );
    }
    log
}

fn sorted(mut kinds: Vec<String>) -> Vec<String> {
    kinds.sort();
    kinds
}

#[test]
fn a_bot_reaches_the_bots_it_oversees_and_not_the_bots_they_oversee() {
    // Bob asks first, so a grant that followed chains would already be in place.
    let mut log = chain();
    let bob = log.kinds(&bot("bob", &["carol"]), filter());
    assert_eq!(sorted(bob), ["bob.one", "carol.one"]);
    let alice = log.kinds(&bot("alice", &["bob"]), filter());
    assert_eq!(sorted(alice), ["alice.one", "bob.one"]);
    // And the other way round, in a database where alice has asked first.
    let mut log = chain();
    let alice = log.kinds(&bot("alice", &["bob"]), filter());
    assert_eq!(sorted(alice), ["alice.one", "bob.one"]);
    let bob = log.kinds(&bot("bob", &["carol"]), filter());
    assert_eq!(sorted(bob), ["bob.one", "carol.one"]);
    let alice = log.kinds(&bot("alice", &["bob"]), filter());
    assert_eq!(
        sorted(alice),
        ["alice.one", "bob.one"],
        "bob's list is not alice's"
    );
    // A raw statement reaches no further than a filter does.
    let rows = log
        .sql(
            &bot("alice", &["bob"]),
            "select distinct bot from steps order by 1",
        )
        .unwrap();
    assert_eq!(rows, [[json!("alice")], [json!("bob")]]);
}

#[test]
fn a_bot_reaches_exactly_the_list_it_asks_with() {
    let mut log = chain();
    assert_eq!(
        sorted(log.kinds(&bot("alice", &["bob", "carol"]), filter())),
        ["alice.one", "bob.one", "carol.one"]
    );
    // The list as given now: bob is no longer overseen, and carol still is.
    assert_eq!(
        sorted(log.kinds(&bot("alice", &["carol"]), filter())),
        ["alice.one", "carol.one"]
    );
    assert_eq!(log.kinds(&bot("alice", &[]), filter()), ["alice.one"]);
    // A reader sees the plain ids it reaches and no one else's.
    let reach = log
        .sql(
            &bot("alice", &["carol"]),
            "select kind, id from botd_reach order by id",
        )
        .unwrap();
    assert_eq!(
        reach,
        [[json!("b"), json!("alice")], [json!("b"), json!("carol")]]
    );
}

/// A log of the size the reviewers measured: 100 000 events and 300 000
/// steps, spread over 1 000 sessions, a third of the steps also a bot's.
/// The SQL of a thread id from `n`, which the bulk log spreads its rows over.
/// Thread `k` is `ThreadId::from_u128(k)`.
const BULK_THREAD: &str = "('00000000-0000-0000-0000-' || lpad(to_hex(n % 1000), 12, '0'))";

/// The session of the bulk log that went quiet.
const QUIET: ThreadId = ThreadId::from_u128(0xffff);

fn bulk() -> Log {
    let log = Log::new();
    log.session.execute(&format!(
        "INSERT INTO steps (id, at, bot, session, thread, kind, phase, origin, summary)
         SELECT ('018f0000-0000-7000-8000-' || lpad(to_hex(n), 12, '0'))::uuid,
                timestamptz '2026-06-01 00:00:00+00' + n * interval '10 milliseconds',
                CASE WHEN n % 3 = 0 THEN 'bot' || (n % 100) END,
                {BULK_THREAD}, {BULK_THREAD},
                'tool.call', 'point', '\"daemon\"', 'step ' || n
         FROM generate_series(1, 300000) AS n"
    ));
    log.session.execute(&format!(
        "INSERT INTO events (sequence, stream, version, command_id, recorded_at, schema_version,
                             type, payload)
         SELECT n, 'thread:' || {BULK_THREAD}, n / 1000 + 1, 'c' || n,
                1780272000000 + n * 30, 1, 'turn_queued',
                '{{\"type\":\"turn_queued\",\"turn\":\"t' || n || '\"}}'
         FROM generate_series(1, 100000) AS n"
    ));
    // A session that went quiet long before the rest, so the newest rows of
    // the log are all someone else's.
    for n in 1..=3 {
        let quiet = QUIET;
        log.session.execute(&format!(
            "INSERT INTO steps (id, at, session, thread, kind, origin, summary)
             VALUES ('018e0000-0000-7000-8000-{n:012x}', timestamptz '2026-05-01 00:00:00+00' + {n} * interval '1 second',
                     '{quiet}', '{quiet}', 'tool.call', '\"daemon\"', 'old {n}')"
        ));
    }
    // What autovacuum would have done by the time anyone reads.
    log.session.execute("ANALYZE steps");
    log.session.execute("ANALYZE events");
    log
}

#[test]
fn a_reader_of_a_large_log_is_as_quick_as_an_index_allows() {
    let mut log = bulk();
    let slowest = |log: &mut Log, viewer: &Viewer, filter: ActivityFilter| {
        // The first run finds out what is cached, so the second is the one timed.
        let first = log.rows(viewer, filter.clone()).len();
        let started = std::time::Instant::now();
        let rows = log.rows(viewer, filter);
        assert_eq!(rows.len(), first);
        (rows.len(), started.elapsed())
    };
    let newest = ActivityFilter {
        limit: Some(100),
        order: ActivityOrder::Desc,
        ..filter()
    };
    let by_kind = ActivityFilter {
        kind: vec!["tool.*".into()],
        since: Some(bound("2026-06-01T00:10:00Z")),
        ..filter()
    };
    let mut report = Vec::new();
    for (name, viewer) in [
        ("session", Viewer::Session(ThreadId::from_u128(7))),
        ("quiet session", Viewer::Session(QUIET)),
        ("bot", bot("bot7", &["bot8", "bot9"])),
        ("admin", Viewer::Admin),
    ] {
        for (what, f) in [("newest", &newest), ("kind and time", &by_kind)] {
            let (rows, took) = slowest(&mut log, &viewer, f.clone());
            report.push(format!("{name} {what}: {rows} rows in {took:?}"));
            assert!(
                took < Duration::from_secs(1),
                "{name} {what} took {took:?} for {rows} rows"
            );
        }
    }
    // A follower's poll: the rows written after the newest one.
    let newest = log.rows(
        &Viewer::Admin,
        ActivityFilter {
            order_by: ActivityOrderBy::Written,
            order: ActivityOrder::Desc,
            limit: Some(1),
            ..filter()
        },
    );
    let cursor = cursor(&newest[0], "written");
    let poll = ActivityFilter {
        order_by: ActivityOrderBy::Written,
        after: Some(cursor),
        ..filter()
    };
    for (name, viewer) in [
        ("admin", Viewer::Admin),
        ("session", Viewer::Session(ThreadId::from_u128(7))),
    ] {
        let (rows, took) = slowest(&mut log, &viewer, poll.clone());
        report.push(format!(
            "{name} poll after the newest: {rows} rows in {took:?}"
        ));
        assert!(took < Duration::from_secs(1), "{name} poll took {took:?}");
    }
    eprintln!("{}", report.join("\n"));
}

#[test]
fn prune_deletes_the_body_files_nothing_names_any_more() {
    let mut log = Log::new();
    let folder = tempfile::tempdir().unwrap();
    let files = Attachments::open(folder.path()).unwrap();
    let put = |text: &str| files.put(text.as_bytes()).unwrap();
    let (alone, shared, event) = (put("alone"), put("shared"), put("event"));
    let step = |n: u32, at: &str, hash: &botd_domain::ContentHash| {
        format!(
            "('018f0000-0000-7000-8000-{n:012x}', '{at}', 's1', 's1', 'k', '\"daemon\"', 'x', '{hash}')"
        )
    };
    log.session.execute(&format!(
        "INSERT INTO steps (id, at, session, thread, kind, origin, summary, body_attachment) VALUES {}, {}, {}, {}",
        step(1, "2020-01-01 00:00:00+00", &alone),
        step(2, "2020-01-01 00:00:01+00", &shared),
        step(3, "2020-01-01 00:00:02+00", &event),
        step(4, "2099-01-01 00:00:00+00", &shared),
    ));
    log.session.execute(&format!(
        "INSERT INTO events (sequence, stream, version, command_id, recorded_at, schema_version, type, payload)
         VALUES (1, 'thread:s1', 1, 'c1', 1780308061000, 1, 'turn_queued',
                 '{{\"attachments\":[{{\"hash\":\"{event}\"}}]}}')"
    ));
    let gone = log.reader.prune(&bound("1d"), &files).unwrap();
    assert_eq!((gone.steps, gone.bodies, gone.left), (3, 1, 0));
    let exists = |hash: &botd_domain::ContentHash| folder.path().join(hash.hex()).exists();
    assert!(!exists(&alone), "no step names it any more");
    assert!(exists(&shared), "a step that remains names it");
    assert!(exists(&event), "an event names it");
    // A file that is already gone is not an error, and not counted.
    let again = log.reader.prune(&bound("1d"), &files).unwrap();
    assert_eq!((again.steps, again.bodies, again.left), (0, 0, 0));
}

/// The files of the steps a prune deleted are queued with them, so a file the
/// prune could not remove, or never got to, is not lost: the next prune,
/// whether it deletes a step or not, takes it.
#[test]
fn a_body_file_a_prune_could_not_remove_goes_with_the_next_prune() {
    let mut log = Log::new();
    let folder = tempfile::tempdir().unwrap();
    let files = Attachments::open(folder.path()).unwrap();
    let hash = files.put(&b"a body"[..]).unwrap();
    log.session.execute(&format!(
        "INSERT INTO steps (id, at, session, thread, kind, origin, summary, body_attachment)
         VALUES ('018f0000-0000-7000-8000-000000000001', '2020-01-01 00:00:00+00', 's1', 's1',
                 'k', '\"daemon\"', 'x', '{hash}')"
    ));
    // A directory in the file's place cannot be removed as a file.
    let path = folder.path().join(hash.hex());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    let first = log.reader.prune(&bound("1d"), &files).unwrap();
    assert_eq!((first.steps, first.bodies, first.left), (1, 0, 1));
    assert_eq!(
        count(&log.session, "SELECT count(*) FROM botd_body_files"),
        1
    );

    std::fs::remove_dir(&path).unwrap();
    assert_eq!(files.put(&b"a body"[..]).unwrap(), hash);
    let second = log.reader.prune(&bound("1d"), &files).unwrap();
    assert_eq!((second.steps, second.bodies, second.left), (0, 1, 0));
    assert!(!path.exists(), "the later prune removed the file");
    assert_eq!(
        count(&log.session, "SELECT count(*) FROM botd_body_files"),
        0
    );
}

/// A prune checks that no step names a file, and removes it, holding the
/// write lock, and a writer holds it from before it writes a body file until
/// the step is committed. So the recorder writes the file only once it has
/// the lock: a file written while another writer holds it could be removed
/// by a prune that ran between the file and its row.
#[test]
fn the_recorder_writes_a_body_file_only_with_the_write_lock() {
    use botd_domain::StepKind;
    use botd_store::{NewStep, Recorder, RecorderSettings, Redactor, StepSink, WRITE_LOCK_TABLE};
    use std::sync::Arc;

    let log = Log::new();
    let folder = tempfile::tempdir().unwrap();
    let sink = StepSink::new(Arc::new(Attachments::open(folder.path()).unwrap()), 10);
    let recorder = Recorder::start(
        log.db.target(),
        Durability::Full,
        sink,
        Redactor::new(),
        RecorderSettings::default(),
        botd_store::testing::origin(),
    )
    .unwrap();
    let engine = log.db.session();
    engine.execute(&format!(
        "BEGIN; LOCK TABLE {WRITE_LOCK_TABLE} IN EXCLUSIVE MODE"
    ));
    recorder.record(
        NewStep::point(botd_store::testing::origin(), StepKind::PromptSent, "big")
            .with_body(json!({"text": "x".repeat(100)})),
    );
    std::thread::sleep(Duration::from_millis(500));
    let files = || std::fs::read_dir(folder.path()).unwrap().count();
    assert_eq!(
        files(),
        0,
        "the recorder wrote the file before it had the lock"
    );

    engine.execute("COMMIT");
    assert!(recorder.flush(Duration::from_secs(10)));
    assert_eq!(files(), 1);
    let linked = log
        .session
        .scalar("SELECT body_attachment FROM steps WHERE kind = 'prompt.sent'");
    assert!(
        folder
            .path()
            .join(linked.strip_prefix("sha256:").unwrap())
            .exists(),
        "{linked}"
    );
}

/// A follower goes on from the last row it saw by when rows were written, so
/// a row must not commit with an earlier time than a row already seen. The
/// engine's commit holds the write lock from its first insert to its commit,
/// and the recorder, which writes the other steps, waits for it as any writer
/// does: a recorded step that did not would commit first with the earlier
/// clock, and the follower, already past it, would never see the engine's.
#[test]
fn a_follower_misses_no_row_that_commits_while_another_is_in_flight() {
    use botd_domain::StepKind;
    use botd_store::{NewStep, Recorder, RecorderSettings, Redactor, StepSink, WRITE_LOCK_TABLE};

    let mut log = Log::new();
    let recorder = Recorder::start(
        log.db.target(),
        Durability::Full,
        StepSink::inline_only(),
        Redactor::new(),
        RecorderSettings::default(),
        botd_store::testing::origin(),
    )
    .unwrap();
    log.step("10:00:01", (None, Some("s1")), "first", "first");

    let engine = log.db.session();
    engine.execute(&format!(
        "BEGIN; LOCK TABLE {WRITE_LOCK_TABLE} IN EXCLUSIVE MODE"
    ));
    engine.execute(
        "INSERT INTO steps (id, at, session, thread, kind, origin, summary)
         VALUES ('018f0000-0000-7000-8000-0000000000ff', now(), 's', 's', 'engine', '\"daemon\"', 'engine')",
    );
    recorder.record(NewStep::point(
        botd_store::testing::origin(),
        StepKind::PromptSent,
        "recorded",
    ));
    std::thread::sleep(Duration::from_millis(500));

    let poll = |log: &mut Log, after: Option<ActivityCursor>| {
        log.rows(
            &Viewer::Admin,
            ActivityFilter {
                order_by: ActivityOrderBy::Written,
                after,
                ..filter()
            },
        )
    };
    let kinds = |rows: &[Value]| -> Vec<String> {
        rows.iter()
            .map(|r| r["kind"].as_str().unwrap().to_owned())
            .collect()
    };
    let seen = poll(&mut log, None);
    assert_eq!(kinds(&seen), ["first"], "the recorded step waits its turn");
    let cursor = cursor(seen.last().unwrap(), "written");

    engine.execute("COMMIT");
    assert!(recorder.flush(Duration::from_secs(10)));
    let next = poll(&mut log, Some(cursor));
    assert_eq!(
        kinds(&next),
        ["engine", "prompt.sent"],
        "the engine's step committed first and was written first"
    );
}

#[test]
fn a_step_written_late_is_found_by_when_it_was_written() {
    let mut log = Log::new();
    let first = log.step("10:00:05", (None, Some("s1")), "first", "first");
    let last = log.rows(
        &Viewer::Admin,
        ActivityFilter {
            order_by: ActivityOrderBy::Written,
            order: ActivityOrder::Desc,
            limit: Some(1),
            ..filter()
        },
    );
    assert_eq!(last[0]["id"], first.as_str());
    let (written, at) = (cursor(&last[0], "written"), cursor(&last[0], "at"));
    // Stamped an hour before the first, and written after it.
    log.step("09:00:00", (None, Some("s1")), "late", "late");
    let after_written = |log: &mut Log, by, after: &ActivityCursor| {
        log.kinds(
            &Viewer::Admin,
            ActivityFilter {
                order_by: by,
                after: Some(after.clone()),
                ..filter()
            },
        )
    };
    assert_eq!(
        after_written(&mut log, ActivityOrderBy::Written, &written),
        ["late"]
    );
    assert!(
        after_written(&mut log, ActivityOrderBy::At, &at).is_empty(),
        "going by when it happened, the late step is before the cursor"
    );
    // Spans have no write order.
    let spans = log.reader.query(
        &Viewer::Admin,
        &ask(ActivityFilter {
            order_by: ActivityOrderBy::Written,
            select: ActivitySelect::Spans,
            ..filter()
        }),
    );
    assert!(matches!(spans, Err(LogError::Invalid(_))), "{spans:?}");
}
