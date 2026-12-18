//! Reading the activity log as a role, and pruning it.
//!
//! A [`LogReader`] answers three kinds of question about the `activity` and
//! `spans` views: a filter, one row in full, and a read-only SQL statement.
//! Who is asking decides what the answer can hold: see [`Viewer`].
//!
//! # How a reader is kept in its rows
//!
//! Row-level security on `events` and `steps` (migration 3) shows a role the
//! rows of that role only. The admin path, which is the user, is the login
//! botd runs everything else with, and the tables' owner or a superuser is
//! not subject to the policies, so it reads everything.
//!
//! An agent's question runs on a second connection, logged in as a role that
//! can do nothing: it holds no privilege on any table and no standing right
//! to switch to another role. A transaction on that connection
//!
//! 1. grants the one role it needs to the login, with `SET`, which the login
//!    may do because it holds the role with `ADMIN OPTION`;
//! 2. becomes read-only, which cannot be undone after a statement has run;
//! 3. sets a statement timeout and `SET LOCAL ROLE` to that role;
//! 4. runs the statement, and always rolls back, so the grant never outlives
//!    the transaction;
//! 5. lets go of every lock the session holds, on both connections. A
//!    rollback ends a transaction's locks and none of the session's, so a
//!    statement that took one with `pg_advisory_lock` would otherwise hold it
//!    until its connection closed. The migration also revokes from `PUBLIC`
//!    the right to take them, where it may.
//!
//! `RESET ROLE` and `SET ROLE botd` therefore land on a login that reads
//! nothing, and `SET ROLE` to another bot's role is refused, because the
//! login holds no right to it. A statement is wrapped as the body of a
//! subquery and sent as one prepared statement, so it cannot hold a second
//! statement, nor a `COMMIT` that would keep the grant. See the
//! `activity_reads_are_scoped` tests.
//!
//! The roles are made by `botd_ensure_*` functions that need `CREATEROLE`.
//! Where botd lacks it, the admin path works and an agent's question fails
//! with [`LogError::Unavailable`].

use std::collections::HashSet;
use std::fmt;

use botd_domain::ContentHash;
use postgres::error::SqlState;
use postgres::fallible_iterator::FallibleIterator as _;
use postgres::types::ToSql;
use postgres::{Client, IsolationLevel, Transaction};
use serde_json::Value;

use crate::attachments::Attachments;
use crate::codec::params;
use crate::connection::{self, begin_write};
use crate::error::{OpenError, StoreError};
use crate::meta::{check_not_newer, meta, read_log_id, schema_version, set_meta};
use crate::schema::SCHEMA_VERSION;
use crate::target::Target;

/// The longest a statement of a question may run, as PostgreSQL's
/// `statement_timeout`.
pub const STATEMENT_TIMEOUT_MS: u32 = 10_000;

/// The most rows an answer holds, whatever the question asks for.
pub const MAX_ROWS: u32 = 1000;

/// How many rows a filter returns when it names no limit.
pub const DEFAULT_ROWS: u32 = 100;

/// The most bytes of rows an answer to a SQL statement holds. A larger one
/// fails with [`LogError::TooLarge`].
pub const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// The key in `meta` of the password of the login agents' questions use.
const META_LOGIN_PASSWORD: &str = "log_login_password";

/// Who is asking, which decides which rows the answer can hold.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Viewer {
    /// The user. Reads everything.
    Admin,
    /// A bot's agent. Reads the rows of the bot and of every bot in
    /// `oversees`, the whole set the bot reaches, which the caller works out.
    Bot { name: String, oversees: Vec<String> },
    /// The agent of a session with no bot. Reads that session's rows. The
    /// session is the thread's id until bots exist.
    Session { id: String },
}

/// Which end of a selection a page starts from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Order {
    /// Oldest first.
    #[default]
    Asc,
    /// Newest first.
    Desc,
}

/// What a page is ordered and paged by.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum OrderBy {
    /// The time a step happened. The order a log is read in.
    #[default]
    At,
    /// The time its row was written. Rows are written in this order, so
    /// following a log by it misses none, however late a row is written.
    Written,
}

/// A filter over the `activity` view, or over the `spans` view with
/// [`spans`](Self::spans) or [`open`](Self::open). Every field given must
/// hold for a row to match.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Filter {
    pub bot: Option<String>,
    pub session: Option<String>,
    pub thread: Option<String>,
    /// Matches the `task` column, which no row fills until tasks exist.
    pub task: Option<String>,
    /// Kinds, with `*` for any run of characters. A row matches any one.
    pub kinds: Vec<String>,
    /// A duration ago (`30s`, `15m`, `2h`, `7d`, `1w`), a date or an RFC 3339
    /// instant.
    pub since: Option<String>,
    /// As `since`.
    pub until: Option<String>,
    /// Text the summary or the body holds, ignoring case.
    pub grep: Option<String>,
    pub order: Order,
    /// What `order` and `after` go by. [`OrderBy::Written`] reads rows, not spans.
    pub order_by: OrderBy,
    /// From 1 to [`MAX_ROWS`]. [`DEFAULT_ROWS`] when absent.
    pub limit: Option<u32>,
    /// The `next` of an earlier answer.
    pub after: Option<String>,
    pub spans: bool,
    /// Spans that have not ended. Implies `spans`.
    pub open: bool,
}

/// A question.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Query {
    Filter(Filter),
    /// One row, or one span, by its id or by the end of it. At least eight
    /// hex digits.
    Show(String),
    /// One read-only statement, which returns at most `limit` rows.
    Sql {
        statement: String,
        limit: Option<u32>,
    },
}

/// What a question got. Rows and spans are the JSON objects the views hold,
/// which `botd-protocol` types.
#[derive(Clone, PartialEq, Debug)]
pub enum Answer {
    Rows {
        rows: Vec<Value>,
        /// The cursor of the page after this one, absent on the last.
        next: Option<String>,
    },
    Spans {
        spans: Vec<Value>,
        next: Option<String>,
    },
    Row(Value),
    Span(Value),
    Sql {
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
        truncated: bool,
    },
}

/// What a prune removed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pruned {
    /// The steps deleted.
    pub steps: u64,
    /// The body files deleted, which no remaining step or event names.
    pub bodies: u64,
}

/// Why a question or a prune failed.
#[derive(Debug)]
pub enum LogError {
    /// The statement is not a plain query, or tried to write or to change
    /// its role. Nothing ran.
    NotReadOnly(String),
    /// The statement ran past [`STATEMENT_TIMEOUT_MS`] and was cancelled.
    TimedOut,
    /// A filter or a statement that is not valid, or an id that names no row
    /// or more than one. The message says which.
    Invalid(String),
    /// An agent's role has no login: the database does not let botd make
    /// roles, or would not let the login connect.
    Unavailable(String),
    /// The answer holds more than [`MAX_ANSWER_BYTES`].
    TooLarge,
    Storage(StoreError),
}

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReadOnly(why) | Self::Invalid(why) | Self::Unavailable(why) => {
                f.write_str(why)
            }
            Self::TimedOut => write!(
                f,
                "the query ran for more than {} seconds and was cancelled",
                STATEMENT_TIMEOUT_MS / 1000
            ),
            Self::TooLarge => write!(
                f,
                "the answer is larger than {} MiB; ask for fewer rows or columns",
                MAX_ANSWER_BYTES / (1024 * 1024)
            ),
            Self::Storage(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for LogError {
    fn from(e: StoreError) -> Self {
        Self::Storage(e)
    }
}

impl From<postgres::Error> for LogError {
    fn from(e: postgres::Error) -> Self {
        Self::Storage(e.into())
    }
}

/// The login agents' questions use, as far as it could be made.
enum Login {
    Ready { target: Box<Target>, name: String },
    Unavailable(String),
}

/// Connections to the database that read the activity log.
///
/// A question takes `&mut self`, so one runs at a time: the caller keeps the
/// reader behind a lock, and a question that waits for another waits for at
/// most [`STATEMENT_TIMEOUT_MS`].
pub struct LogReader {
    /// The login botd runs with. It reads as the user and makes the roles.
    admin: Client,
    target: Target,
    login: Login,
    /// The login's own connection, opened when an agent first asks and
    /// again when it closes.
    agent: Option<Client>,
    timeout_ms: u32,
}

impl LogReader {
    /// Opens the database `target` names, which [`Store::open`](crate::Store::open)
    /// has already made and migrated, makes the role agents log in as if
    /// the database lets botd, and opens no connection for agents until one
    /// asks.
    pub fn open(target: &Target) -> Result<Self, OpenError> {
        let mut admin = connection::open(target, None)?;
        check_not_newer(&mut admin)?;
        let schema = schema_version(&mut admin)?;
        if schema != SCHEMA_VERSION {
            return Err(StoreError::other(format!(
                "the database has schema {schema}, not {SCHEMA_VERSION}; open it with Store::open first"
            ))
            .into());
        }
        read_log_id(&mut admin)?;
        let login = make_login(&mut admin, target)?;
        Ok(Self {
            admin,
            target: target.clone(),
            login,
            agent: None,
            timeout_ms: STATEMENT_TIMEOUT_MS,
        })
    }

    /// Sets how long a statement may run, in place of
    /// [`STATEMENT_TIMEOUT_MS`]. For a test that must not wait ten seconds.
    pub fn set_statement_timeout(&mut self, ms: u32) {
        self.timeout_ms = ms;
    }

    /// Answers `query` as `viewer`.
    pub fn query(&mut self, viewer: &Viewer, query: &Query) -> Result<Answer, LogError> {
        let plan = plan(query)?;
        match viewer {
            Viewer::Admin => {
                let timeout_ms = self.timeout_ms;
                let admin = self.admin_client()?;
                let mut tx = admin
                    .build_transaction()
                    .isolation_level(IsolationLevel::RepeatableRead)
                    .read_only(true)
                    .start()?;
                set_limits(&mut tx, timeout_ms)?;
                let answer = plan.run(&mut tx);
                tx.rollback()?;
                release_locks(admin)?;
                answer
            }
            Viewer::Bot { name, oversees } => {
                let reader = self.ensure_role(
                    "SELECT botd_ensure_bot_role($1, $2)",
                    params![name, oversees],
                )?;
                self.run_as(&reader, &plan)
            }
            Viewer::Session { id } => {
                let reader =
                    self.ensure_role("SELECT botd_ensure_session_role($1)", params![id])?;
                self.run_as(&reader, &plan)
            }
        }
    }

    /// Deletes the steps recorded before `before`: a duration ago, a date or
    /// an RFC 3339 instant, and then the body files in `files` that no step
    /// left links. Never deletes an event, and a span cut by the instant
    /// keeps whichever of its two rows is newer.
    ///
    /// A body file is named by its hash, so another step, or a file you
    /// attached, may be the same file. The file stays while a step or an
    /// event names it.
    pub fn prune(&mut self, before: &str, files: &Attachments) -> Result<Pruned, LogError> {
        let bound = parse_bound(before).map_err(LogError::Invalid)?;
        let mut sql = Sql::default();
        let at = bound.sql(&mut sql);
        let admin = self.admin_client()?;
        let mut tx = begin_write(admin)?;
        let row = tx
            .query_one(
                &format!("SELECT removed, bodies FROM botd_prune_steps({at})"),
                &sql.refs(),
            )
            .map_err(|e| classify(e, ""))?;
        let (removed, linked): (i64, Vec<String>) = (row.try_get(0)?, row.try_get(1)?);
        tx.commit()?;
        Ok(Pruned {
            steps: u64::try_from(removed).unwrap_or(0),
            bodies: self.remove_bodies(&linked, files)?,
        })
    }

    /// Removes the files of `linked` that no step and no event names.
    ///
    /// The events are read first, outside the write lock, because they are
    /// the larger table. The steps are read under it, and the files go
    /// before it is released, so a step that links a file is written either
    /// before the check, which then keeps the file, or after the removal,
    /// when it writes the file again.
    fn remove_bodies(&mut self, linked: &[String], files: &Attachments) -> Result<u64, LogError> {
        if linked.is_empty() {
            return Ok(0);
        }
        let admin = self.admin_client()?;
        let named: HashSet<String> = admin
            .query(
                "SELECT DISTINCT m[1] FROM events e,
                    LATERAL regexp_matches(e.payload, '(sha256:[0-9a-f]{64})', 'g') AS m
                 WHERE e.payload LIKE '%sha256:%'",
                &[],
            )?
            .iter()
            .map(|row| row.try_get(0))
            .collect::<Result<_, _>>()?;
        let mut tx = begin_write(admin)?;
        let unlinked: Vec<String> = tx
            .query(
                "SELECT h FROM unnest($1::text[]) AS h
                 WHERE NOT EXISTS (SELECT 1 FROM steps WHERE body_attachment = h)",
                params![linked],
            )?
            .iter()
            .map(|row| row.try_get(0))
            .collect::<Result<_, _>>()?;
        let mut removed = 0;
        for hash in unlinked.iter().filter(|h| !named.contains(*h)) {
            if let Ok(hash) = hash.parse::<ContentHash>()
                && files.remove(&hash).unwrap_or(false)
            {
                removed += 1;
            }
        }
        tx.rollback()?;
        Ok(removed)
    }

    fn admin_client(&mut self) -> Result<&mut Client, LogError> {
        if self.admin.is_closed() {
            self.admin = connection::open(&self.target, None)?;
        }
        Ok(&mut self.admin)
    }

    /// Makes the role for a viewer, and returns its name. The function
    /// creates what is missing and changes nothing when it is all there.
    fn ensure_role(
        &mut self,
        call: &str,
        args: &[&(dyn ToSql + Sync)],
    ) -> Result<String, LogError> {
        if let Login::Unavailable(why) = &self.login {
            return Err(LogError::Unavailable(why.clone()));
        }
        let admin = self.admin_client()?;
        let mut tx = admin.transaction()?;
        let role: String = tx.query_one(call, args)?.try_get(0)?;
        tx.commit()?;
        Ok(role)
    }

    fn agent_client(&mut self) -> Result<&mut Client, LogError> {
        let Login::Ready { target, .. } = &self.login else {
            return Err(LogError::Unavailable(
                "the activity log has no login".into(),
            ));
        };
        if self.agent.as_ref().is_none_or(Client::is_closed) {
            let client = connection::open(target, None).map_err(|e| {
                LogError::Unavailable(format!("the login for the activity log failed: {e}"))
            })?;
            self.agent = Some(client);
        }
        self.agent
            .as_mut()
            .ok_or_else(|| LogError::Unavailable("the activity log has no login".into()))
    }

    /// Runs the plan as `role`, on the login's connection. See the module
    /// docs for why this keeps the statement in the role's rows.
    fn run_as(&mut self, role: &str, plan: &Plan) -> Result<Answer, LogError> {
        let Login::Ready { name: login, .. } = &self.login else {
            return Err(LogError::Unavailable(
                "the activity log has no login".into(),
            ));
        };
        let login = login.clone();
        let timeout_ms = self.timeout_ms;
        let client = self.agent_client()?;
        let mut tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()?;
        // The role names are hex and a tag, made by botd, and quoted anyway.
        tx.batch_execute(&format!(
            "GRANT \"{role}\" TO \"{login}\" WITH SET TRUE, INHERIT FALSE;
             SET TRANSACTION READ ONLY"
        ))?;
        set_limits(&mut tx, timeout_ms)?;
        tx.batch_execute(&format!("SET LOCAL ROLE \"{role}\""))?;
        let answer = plan.run(&mut tx);
        // Always a rollback: the grant above lives only in this transaction.
        let ended = tx.rollback();
        let released = release_locks(client);
        let answer = answer?;
        ended?;
        released?;
        Ok(answer)
    }
}

/// Lets go of every lock the session holds. A rollback ends the
/// transaction's locks and none of the session's, and a statement can take a
/// session-level advisory lock where the migration could not revoke the
/// right to. Run after every question, so no statement outlives itself.
fn release_locks(client: &mut Client) -> Result<(), LogError> {
    client.batch_execute("SELECT pg_advisory_unlock_all()")?;
    Ok(())
}

/// Settings every question runs under.
fn set_limits(tx: &mut Transaction<'_>, timeout_ms: u32) -> Result<(), LogError> {
    tx.batch_execute(&format!(
        "SET LOCAL statement_timeout = {timeout_ms};
         SET LOCAL TimeZone = 'UTC'"
    ))?;
    Ok(())
}

/// Makes the login agents use, and finds its password: the one the database
/// keeps in `meta`, or a new one. A database that does not let botd make
/// roles leaves the login unavailable and everything else working.
fn make_login(admin: &mut Client, target: &Target) -> Result<Login, StoreError> {
    let mut tx = begin_write(admin)?;
    let password = if let Some(password) = meta(&mut tx, META_LOGIN_PASSWORD)? {
        password
    } else {
        let password = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        set_meta(&mut tx, META_LOGIN_PASSWORD, &password)?;
        password
    };
    // The server gets the verifier, never the password, so no log of its
    // statements holds the password.
    let verifier = postgres_protocol::password::scram_sha_256(password.as_bytes());
    let made = {
        let mut savepoint = tx.transaction()?;
        match savepoint.query_one("SELECT botd_ensure_log_roles($1)", params![verifier]) {
            Ok(row) => {
                let name: String = row.try_get(0)?;
                savepoint.commit()?;
                Ok(name)
            }
            Err(e) if e.code() == Some(&SqlState::INSUFFICIENT_PRIVILEGE) => Err(format!(
                "botd cannot make the roles that scope the activity log, because its login lacks \
                 CREATEROLE: {e}. The user can still read it"
            )),
            Err(e) => return Err(e.into()),
        }
    };
    match made {
        Ok(name) => {
            tx.commit()?;
            Ok(Login::Ready {
                target: Box::new(target.with_login(&name, &password)),
                name,
            })
        }
        Err(why) => {
            // The password is not kept for a login that does not exist.
            tx.rollback()?;
            Ok(Login::Unavailable(why))
        }
    }
}

// ---- Planning a question ----------------------------------------------------

/// A question made into SQL.
enum Plan {
    Rows { sql: Sql, limit: usize, spans: bool },
    Show { id: String },
    Sql { statement: String, limit: usize },
}

fn plan(query: &Query) -> Result<Plan, LogError> {
    match query {
        Query::Filter(filter) => filter_plan(filter),
        Query::Show(id) => Ok(Plan::Show {
            id: normalize_id(id)?,
        }),
        Query::Sql { statement, limit } => {
            let limit = limit.unwrap_or(MAX_ROWS);
            if limit == 0 || limit > MAX_ROWS {
                return Err(LogError::Invalid(format!(
                    "the limit is from 1 to {MAX_ROWS} rows, not {limit}"
                )));
            }
            Ok(Plan::Sql {
                statement: statement.clone(),
                limit: limit as usize,
            })
        }
    }
}

/// A statement under construction: its text and its parameters, which are
/// numbered in the order they are added.
#[derive(Default)]
struct Sql {
    text: String,
    params: Vec<Box<dyn ToSql + Sync>>,
}

impl Sql {
    /// Adds a parameter and returns its number.
    fn param(&mut self, value: impl ToSql + Sync + 'static) -> usize {
        self.params.push(Box::new(value));
        self.params.len()
    }

    fn refs(&self) -> Vec<&(dyn ToSql + Sync)> {
        self.params.iter().map(|p| &**p as _).collect()
    }
}

/// An instant a filter names.
#[derive(Clone, PartialEq, Debug)]
enum Bound {
    Ago(f64),
    Instant(String),
}

impl Bound {
    /// The SQL for the instant, adding its parameter.
    fn sql(&self, sql: &mut Sql) -> String {
        match self {
            Self::Ago(seconds) => {
                let n = sql.param(*seconds);
                format!("now() - make_interval(secs => ${n}::float8)")
            }
            Self::Instant(text) => {
                let n = sql.param(text.clone());
                format!("${n}::text::timestamptz")
            }
        }
    }
}

/// `30s`, `15m`, `2h`, `7d` and `1w` are durations ago. A date, or a date
/// and a time with an offset, is an instant. Anything else is refused here
/// rather than guessed at by the server.
fn parse_bound(text: &str) -> Result<Bound, String> {
    let text = text.trim();
    let invalid = || {
        format!(
            "`{text}` is not a time: use a duration such as 30m, 2h or 7d, a date such as \
             2026-12-18, or an RFC 3339 instant"
        )
    };
    let Some(last) = text.chars().last() else {
        return Err(invalid());
    };
    if let Some(unit) = match last {
        's' => Some(1.0),
        'm' => Some(60.0),
        'h' => Some(3600.0),
        'd' => Some(86_400.0),
        'w' => Some(604_800.0),
        _ => None,
    } {
        let digits = &text[..text.len() - 1];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            let count: f64 = digits.parse().map_err(|_| invalid())?;
            return Ok(Bound::Ago(count * unit));
        }
    }
    if is_instant(text) {
        Ok(Bound::Instant(text.to_owned()))
    } else {
        Err(invalid())
    }
}

/// `YYYY-MM-DD`, optionally followed by `T` or a space, `HH:MM`, optional
/// `:SS` and `.fraction`, and an optional `Z` or `+HH:MM` offset. Whether the
/// date exists is the server's to say.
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

/// What a view's columns are called, for the two shapes a filter reads.
struct Shape {
    view: &'static str,
    time: &'static str,
    /// The time column for each [`OrderBy`].
    written: Option<&'static str>,
    id: &'static str,
    /// The columns `grep` looks in.
    text: &'static [&'static str],
    select: &'static str,
}

const ROWS: Shape = Shape {
    view: "activity",
    time: "at",
    written: Some("written"),
    id: "id",
    text: &["summary", "body::text"],
    select: "jsonb_build_object('id', id, 'at', at, 'bot', bot, 'session', session, \
             'thread', thread, 'task', task, 'turn', turn, 'kind', kind, 'phase', phase, \
             'span', span, 'origin', origin, 'summary', summary, 'written', written, \
             'has_body', body IS NOT NULL OR body_attachment IS NOT NULL)::text",
};

const SPANS: Shape = Shape {
    view: "spans",
    time: "started",
    written: None,
    id: "start_id",
    text: &["summary", "start_body::text", "end_body::text"],
    select: "jsonb_build_object('span', span, 'kind', kind, 'bot', bot, 'session', session, \
             'thread', thread, 'task', task, 'turn', turn, 'origin', origin, 'summary', summary, \
             'started', started, 'ended', ended, \
             'duration_ms', (extract(epoch FROM duration) * 1000)::float8, 'open', open, \
             'start_id', start_id, 'end_id', end_id)::text",
};

fn filter_plan(filter: &Filter) -> Result<Plan, LogError> {
    let spans = filter.spans || filter.open;
    let shape = if spans { &SPANS } else { &ROWS };
    let limit = filter.limit.unwrap_or(DEFAULT_ROWS);
    if limit == 0 || limit > MAX_ROWS {
        return Err(LogError::Invalid(format!(
            "the limit is from 1 to {MAX_ROWS} rows, not {limit}"
        )));
    }
    let mut sql = Sql::default();
    let mut conditions = Vec::new();
    for (column, value) in [
        ("bot", &filter.bot),
        ("session", &filter.session),
        ("thread", &filter.thread),
        ("task", &filter.task),
    ] {
        if let Some(value) = value {
            let n = sql.param(value.clone());
            conditions.push(format!("{column} = ${n}"));
        }
    }
    if !filter.kinds.is_empty() {
        let patterns: Vec<String> = filter.kinds.iter().map(|k| like_pattern(k, true)).collect();
        let n = sql.param(patterns);
        conditions.push(format!("kind LIKE ANY (${n}::text[])"));
    }
    for (value, op) in [(&filter.since, ">="), (&filter.until, "<=")] {
        if let Some(value) = value {
            let bound = parse_bound(value).map_err(LogError::Invalid)?;
            let at = bound.sql(&mut sql);
            conditions.push(format!("{} {op} {at}", shape.time));
        }
    }
    if let Some(text) = &filter.grep {
        let n = sql.param(format!("%{}%", like_pattern(text, false)));
        let any: Vec<String> = shape
            .text
            .iter()
            .map(|c| format!("{c} ILIKE ${n}"))
            .collect();
        conditions.push(format!("({})", any.join(" OR ")));
    }
    if filter.open {
        conditions.push("open".to_owned());
    }
    let key = match filter.order_by {
        OrderBy::At => shape.time,
        OrderBy::Written => shape.written.ok_or_else(|| {
            LogError::Invalid("spans cannot be ordered by when they were written".to_owned())
        })?,
    };
    let (order, past) = match filter.order {
        Order::Asc => ("ASC", ">"),
        Order::Desc => ("DESC", "<"),
    };
    if let Some(after) = &filter.after {
        let (at, id) = after
            .split_once('|')
            .filter(|(at, id)| is_instant(at) && id.len() == 36)
            .ok_or_else(|| LogError::Invalid(format!("`{after}` is not a cursor from `next`")))?;
        let (a, i) = (sql.param(at.to_owned()), sql.param(id.to_owned()));
        conditions.push(format!(
            "({key}, {}) {past} (${a}::text::timestamptz, ${i}::text::uuid)",
            shape.id
        ));
    }
    let wheres = if conditions.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conditions.join(" AND "))
    };
    let id = shape.id;
    let n = sql.param(i64::from(limit) + 1);
    let text = format!(
        "SELECT {select}, to_char({key} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') \
         || '|' || {id}::text FROM {view}{wheres} ORDER BY {key} {order}, {id} {order} LIMIT ${n}",
        select = shape.select,
        view = shape.view,
    );
    sql.text = text;
    Ok(Plan::Rows {
        sql,
        limit: limit as usize,
        spans,
    })
}

// ---- Running a plan ---------------------------------------------------------

impl Plan {
    fn run(&self, tx: &mut Transaction<'_>) -> Result<Answer, LogError> {
        match self {
            Self::Rows { sql, limit, spans } => run_filter(tx, sql, *limit, *spans),
            Self::Show { id } => run_show(tx, id),
            Self::Sql { statement, limit } => run_sql(tx, statement, *limit),
        }
    }
}

fn run_filter(
    tx: &mut Transaction<'_>,
    sql: &Sql,
    limit: usize,
    spans: bool,
) -> Result<Answer, LogError> {
    let found = tx
        .query(&sql.text, &sql.refs())
        .map_err(|e| classify(e, ""))?;
    let more = found.len() > limit;
    let mut rows = Vec::with_capacity(found.len().min(limit));
    let mut next = None;
    for row in found.iter().take(limit) {
        rows.push(json_at(row, 0)?);
        if more {
            next = Some(row.try_get::<_, String>(1)?);
        }
    }
    Ok(if spans {
        Answer::Spans { spans: rows, next }
    } else {
        Answer::Rows { rows, next }
    })
}

fn json_at(row: &postgres::Row, idx: usize) -> Result<Value, LogError> {
    let text: String = row.try_get(idx)?;
    serde_json::from_str(&text).map_err(|e| StoreError::from(e).into())
}

/// The row whose id is, or ends with, `id`, else the span.
fn run_show(tx: &mut Transaction<'_>, id: &str) -> Result<Answer, LogError> {
    const ROW: &str = "jsonb_build_object('id', id, 'at', at, 'bot', bot, 'session', session, \
        'thread', thread, 'task', task, 'turn', turn, 'kind', kind, 'phase', phase, \
        'span', span, 'origin', origin, 'summary', summary, 'body', body, \
        'body_attachment', body_attachment)::text";
    const SPAN: &str = "jsonb_build_object('span', span, 'kind', kind, 'bot', bot, \
        'session', session, 'thread', thread, 'task', task, 'turn', turn, 'origin', origin, \
        'summary', summary, 'started', started, 'ended', ended, \
        'duration_ms', (extract(epoch FROM duration) * 1000)::float8, 'open', open, \
        'start_id', start_id, 'end_id', end_id, 'start_body', start_body, 'end_body', end_body, \
        'start_attachment', start_attachment, 'end_attachment', end_attachment)::text";
    let matches = |column: &str| {
        if id.len() == 32 {
            format!("replace({column}::text, '-', '') = $1")
        } else {
            format!("replace({column}::text, '-', '') LIKE '%' || $1")
        }
    };
    let rows = tx
        .query(
            &format!("SELECT {ROW} FROM activity WHERE {} LIMIT 2", matches("id")),
            params![id],
        )
        .map_err(|e| classify(e, ""))?;
    let spans = if rows.is_empty() {
        tx.query(
            &format!("SELECT {SPAN} FROM spans WHERE {} LIMIT 2", matches("span")),
            params![id],
        )
        .map_err(|e| classify(e, ""))?
    } else {
        Vec::new()
    };
    match (rows.as_slice(), spans.as_slice()) {
        ([row], _) => Ok(Answer::Row(json_at(row, 0)?)),
        ([], [span]) => Ok(Answer::Span(json_at(span, 0)?)),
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
fn run_sql(tx: &mut Transaction<'_>, statement: &str, limit: usize) -> Result<Answer, LogError> {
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
        return Ok(Answer::Sql {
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
    Ok(Answer::Sql {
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

/// Which of the refusals a failed statement is.
///
/// `first` is the word the user's statement starts with. A statement that is
/// not a query does not parse as the body of a subquery, and that is the one
/// syntax error that says "not read-only" and not "not valid".
fn classify(e: postgres::Error, first: &str) -> LogError {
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
    fn durations_and_dates_are_times() {
        assert_eq!(parse_bound("90s"), Ok(Bound::Ago(90.0)));
        assert_eq!(parse_bound("2h"), Ok(Bound::Ago(7200.0)));
        assert_eq!(parse_bound("1w"), Ok(Bound::Ago(604_800.0)));
        for instant in [
            "2026-12-18",
            "2026-12-18T10:30",
            "2026-12-18 10:30:15",
            "2026-12-18T10:30:15.123Z",
            "2026-12-18T10:30:15+02:00",
            "2026-12-18T10:30:15-0500",
        ] {
            assert_eq!(
                parse_bound(instant),
                Ok(Bound::Instant(instant.to_owned())),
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
        ] {
            assert!(parse_bound(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_like_pattern_matches_the_text_it_was_made_from() {
        assert_eq!(like_pattern("tool.*", true), "tool.%");
        assert_eq!(like_pattern("100%_done\\", false), "100\\%\\_done\\\\");
        assert_eq!(like_pattern("a*b", false), "a*b");
    }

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
    fn an_id_is_hex_of_at_least_eight_digits() {
        assert_eq!(normalize_id("3F2A9C01").ok().as_deref(), Some("3f2a9c01"));
        assert!(normalize_id("3f2a9c0").is_err());
        assert!(normalize_id("3f2a9c0g1").is_err());
        assert!(normalize_id(&"a".repeat(33)).is_err());
    }
}
