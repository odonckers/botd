//! The one-time import of the SQLite `botd.db` that botd wrote before it ran
//! on PostgreSQL.
//!
//! [`Store::open_importing`](crate::Store::open_importing) calls [`run`] in the
//! write transaction that also rebuilds the read models, so the import and
//! the first read models are one atomic step: a crash, or any error, leaves
//! PostgreSQL as it was, and the next start tries again.
//!
//! The import copies the log as it is: every event with its sequence number,
//! stream version, command id and `recorded_at`; every command receipt; every
//! pending effect with its position, and the position counter where SQLite
//! left it so a position is never used twice; and the log id, so a front end
//! that remembers the log still recognises it. The read models are not
//! copied. The rebuild that follows derives them from the events, as it
//! would have after any upgrade.
//!
//! It happens only when PostgreSQL holds no log at all. A log already there
//! is never touched, so a second start, or a PostgreSQL that has been used,
//! imports nothing, and the file is not read. `botd.db` is opened read-only
//! and kept.

use std::path::Path;

use botd_domain::{EVENT_SCHEMA_VERSION, LogId};
use postgres::Transaction;
use rusqlite::{Connection, OpenFlags, OptionalExtension as _};

use crate::codec::{int, int4, params};
use crate::error::{FormatPart, OpenError, StoreError};
use crate::meta::{meta, set_meta};
use crate::schema::{META_EVENT_SCHEMA_VERSION, META_LOG_ID};

/// The `user_version` of the SQLite store that wrote the file. It had one
/// schema.
const LEGACY_SCHEMA_VERSION: u32 = 1;

/// The `meta` key that records the import. Its value says what came.
pub(crate) const META_IMPORTED: &str = "imported_botd_db";

/// What an import copied.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Imported {
    pub events: u64,
    pub receipts: u64,
    pub pending_effects: u64,
}

/// Imports the log in the SQLite file at `path` into the database the
/// transaction is on, if the file is there and the database holds no log.
/// The transaction holds the write lock.
pub(crate) fn run(tx: &mut Transaction<'_>, path: &Path) -> Result<Option<Imported>, OpenError> {
    if meta(tx, META_IMPORTED)?.is_some() {
        return Ok(None);
    }
    let used: bool = tx
        .query_one(
            "SELECT EXISTS (SELECT 1 FROM events)
                 OR EXISTS (SELECT 1 FROM command_receipts)
                 OR EXISTS (SELECT 1 FROM pending_effects)",
            &[],
        )
        .and_then(|row| row.try_get(0))
        .map_err(StoreError::from)?;
    if used {
        return Ok(None);
    }
    let legacy = |error: Box<dyn std::error::Error + Send + Sync>| OpenError::Import {
        path: path.to_owned(),
        error,
    };
    if !path.try_exists().map_err(|e| legacy(e.into()))? {
        return Ok(None);
    }
    let old = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| legacy(e.into()))?;
    copy(tx, &old).map_err(|failure| match failure {
        Failure::Legacy(error) => legacy(error),
        Failure::Open(error) => error,
    })
}

/// The error for a rebuild that failed after the copy succeeded: the import
/// is what the caller asked for, so the error names it and its file, and the
/// storage error says what PostgreSQL refused.
pub(crate) fn after_copy(path: &Path, error: StoreError) -> OpenError {
    OpenError::Import {
        path: path.to_owned(),
        error: Box::new(AfterCopy(error)),
    }
}

#[derive(Debug)]
struct AfterCopy(StoreError);

impl std::fmt::Display for AfterCopy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "its events were copied, but the read models could not be rebuilt from them: {}",
            self.0
        )
    }
}

impl std::error::Error for AfterCopy {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Why a copy stopped: the old file is wrong, or PostgreSQL said no.
enum Failure {
    Legacy(Box<dyn std::error::Error + Send + Sync>),
    Open(OpenError),
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Self {
        Self::Legacy(e.into())
    }
}

impl<E: Into<StoreError>> From<E> for Failure {
    fn from(e: E) -> Self {
        Self::Open(OpenError::Storage(e.into()))
    }
}

fn wrong(message: impl Into<String>) -> Failure {
    Failure::Legacy(message.into().into())
}

fn copy(tx: &mut Transaction<'_>, old: &Connection) -> Result<Option<Imported>, Failure> {
    let version: u32 = old.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version == 0 {
        // A file with no store in it: botd made it and stopped before it
        // wrote anything.
        return Ok(None);
    }
    if version > LEGACY_SCHEMA_VERSION {
        return Err(Failure::Open(OpenError::NewerDatabase {
            part: FormatPart::Schema,
            found: version,
            supported: LEGACY_SCHEMA_VERSION,
        }));
    }
    let old_meta = |key: &str| -> Result<Option<String>, rusqlite::Error> {
        old.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
    };
    let log_id = old_meta(META_LOG_ID)?.ok_or_else(|| wrong("it has no log id"))?;
    log_id
        .parse::<LogId>()
        .map_err(|e| wrong(format!("its log id `{log_id}` is not one: {e}")))?;
    if let Some(found) = old_meta(META_EVENT_SCHEMA_VERSION)? {
        let found: u32 = found
            .parse()
            .map_err(|e| wrong(format!("its event schema version `{found}`: {e}")))?;
        if found > EVENT_SCHEMA_VERSION {
            return Err(Failure::Open(OpenError::NewerDatabase {
                part: FormatPart::Events,
                found,
                supported: EVENT_SCHEMA_VERSION,
            }));
        }
    }

    let events = copy_events(tx, old)?;
    let receipts = copy_receipts(tx, old)?;
    let pending_effects = copy_pending_effects(tx, old)?;
    set_meta(tx, META_LOG_ID, &log_id)?;
    let imported = Imported {
        events,
        receipts,
        pending_effects,
    };
    set_meta(
        tx,
        META_IMPORTED,
        &format!(
            "{} events, {} receipts and {} pending effects from botd.db",
            imported.events, imported.receipts, imported.pending_effects
        ),
    )?;
    Ok(Some(imported))
}

/// The events in sequence order, with the sequence numbers they had. They
/// must run from 1 without a gap, as the store wrote them, because the next
/// commit takes the highest sequence and adds one.
fn copy_events(tx: &mut Transaction<'_>, old: &Connection) -> Result<u64, Failure> {
    let mut statement = old.prepare(
        "SELECT sequence, stream, version, command_id, recorded_at, schema_version, type,
             payload
         FROM events ORDER BY sequence",
    )?;
    let mut rows = statement.query([])?;
    let mut writer = tx.copy_in(
        "COPY events (sequence, stream, version, command_id, recorded_at, schema_version,
             type, payload) FROM STDIN",
    )?;
    let mut line = Line::default();
    let mut expected = 1_i64;
    while let Some(row) = rows.next()? {
        let sequence: i64 = row.get(0)?;
        if sequence != expected {
            return Err(wrong(format!(
                "its event log has no event {expected}: the next one is {sequence}"
            )));
        }
        expected += 1;
        line.int(sequence);
        line.text(&row.get::<_, String>(1)?);
        line.int(row.get(2)?);
        line.text(&row.get::<_, String>(3)?);
        line.int(row.get(4)?);
        line.int(row.get(5)?);
        line.text(&row.get::<_, String>(6)?);
        line.text(&row.get::<_, String>(7)?);
        line.write_to(&mut writer, || format!("event {sequence}"))?;
    }
    Ok(writer.finish()?)
}

fn copy_receipts(tx: &mut Transaction<'_>, old: &Connection) -> Result<u64, Failure> {
    let mut statement = old.prepare(
        "SELECT command_id, stream, recorded_at, first_sequence, end_sequence, rejection
         FROM command_receipts",
    )?;
    let mut rows = statement.query([])?;
    let mut writer = tx.copy_in(
        "COPY command_receipts (command_id, stream, recorded_at, first_sequence, end_sequence,
             rejection) FROM STDIN",
    )?;
    let mut line = Line::default();
    while let Some(row) = rows.next()? {
        let command_id: String = row.get(0)?;
        line.text(&command_id);
        line.text(&row.get::<_, String>(1)?);
        line.int(row.get(2)?);
        line.opt_int(row.get(3)?);
        line.opt_int(row.get(4)?);
        line.opt_text(row.get::<_, Option<String>>(5)?.as_deref());
        line.write_to(&mut writer, || {
            format!("the receipt of command `{}`", command_id.escape_debug())
        })?;
    }
    Ok(writer.finish()?)
}

/// The pending effects with their positions. `position` is generated
/// `ALWAYS`, which `COPY` cannot override, and there are few of them.
///
/// SQLite's `AUTOINCREMENT` never reuses a position, even one whose effect
/// has been carried out and deleted, and a front end may have seen it. The
/// counter goes on from the larger of that and the highest position left.
fn copy_pending_effects(tx: &mut Transaction<'_>, old: &Connection) -> Result<u64, Failure> {
    let mut statement = old.prepare(
        "SELECT position, command_id, source_command, target, kind, schema_version, payload,
             created_at, attempts, last_attempt_at, last_error
         FROM pending_effects ORDER BY position",
    )?;
    let mut rows = statement.query([])?;
    let mut count = 0_u64;
    let mut highest = 0_i64;
    while let Some(row) = rows.next()? {
        let position: i64 = row.get(0)?;
        highest = highest.max(position);
        let mut texts = Vec::new();
        for column in [1, 2, 3, 4, 6] {
            texts.push(row.get::<_, String>(column)?);
        }
        texts.extend(row.get::<_, Option<String>>(10)?);
        if texts.iter().any(|text| text.contains('\0')) {
            return Err(wrong(format!(
                "the pending effect at position {position} holds a NUL character in a text \
                 column, which PostgreSQL cannot store"
            )));
        }
        tx.execute(
            "INSERT INTO pending_effects (position, command_id, source_command, target, kind,
                 schema_version, payload, created_at, attempts, last_attempt_at, last_error)
             OVERRIDING SYSTEM VALUE
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            params![
                position,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                int4(row.get::<_, i64>(5)?)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                int4(row.get::<_, i64>(8)?)?,
                row.get::<_, Option<i64>>(9)?,
                row.get::<_, Option<String>>(10)?,
            ],
        )?;
        count += 1;
    }
    let counter: Option<i64> = old
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'pending_effects'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let next = highest.max(counter.unwrap_or(0)) + 1;
    tx.execute(
        "SELECT setval(pg_get_serial_sequence('pending_effects', 'position'), $1, false)",
        params![int(next)?],
    )?;
    Ok(count)
}

/// One line of `COPY ... FROM STDIN` in text format: fields separated by
/// tabs, `\N` for null, and backslash, tab, newline and carriage return
/// escaped in text.
#[derive(Default)]
struct Line {
    bytes: Vec<u8>,
    started: bool,
    /// A text field of this line holds a NUL, which neither `COPY` nor a
    /// `text` column takes.
    nul: bool,
}

impl Line {
    fn field(&mut self) {
        if self.started {
            self.bytes.push(b'\t');
        }
        self.started = true;
    }

    fn int(&mut self, n: i64) {
        self.field();
        self.bytes.extend_from_slice(n.to_string().as_bytes());
    }

    fn opt_int(&mut self, n: Option<i64>) {
        match n {
            Some(n) => self.int(n),
            None => self.null(),
        }
    }

    fn null(&mut self) {
        self.field();
        self.bytes.extend_from_slice(b"\\N");
    }

    fn text(&mut self, s: &str) {
        self.field();
        self.nul |= s.contains('\0');
        for byte in s.bytes() {
            match byte {
                b'\\' => self.bytes.extend_from_slice(b"\\\\"),
                b'\t' => self.bytes.extend_from_slice(b"\\t"),
                b'\n' => self.bytes.extend_from_slice(b"\\n"),
                b'\r' => self.bytes.extend_from_slice(b"\\r"),
                other => self.bytes.push(other),
            }
        }
    }

    fn opt_text(&mut self, s: Option<&str>) {
        match s {
            Some(s) => self.text(s),
            None => self.null(),
        }
    }

    /// Ends the line, writes it, and starts the next one empty. A line with
    /// a NUL in it is refused, naming `row`, because PostgreSQL cannot store
    /// one. A JSON payload escapes its NULs, so only a field that was never
    /// JSON can hold one.
    fn write_to(
        &mut self,
        out: &mut impl std::io::Write,
        row: impl FnOnce() -> String,
    ) -> Result<(), Failure> {
        let nul = std::mem::take(&mut self.nul);
        self.bytes.push(b'\n');
        let written = out.write_all(&self.bytes);
        self.bytes.clear();
        self.started = false;
        if nul {
            return Err(wrong(format!(
                "{} holds a NUL character in a text column, which PostgreSQL cannot store",
                row()
            )));
        }
        Ok(written?)
    }
}
