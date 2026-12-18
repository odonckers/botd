//! The search index, a cache of the files in SQLite. It is rebuilt from the
//! files when it is missing or out of date, and each mind's folder is
//! checked against it before every call.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, OptionalExtension as _, Row, params};
use uuid::Uuid;

use crate::file::MemoryFile;
use crate::memory::{Memory, Mind};
use crate::priming::Hit;
use crate::times;

/// Bumped whenever the schema changes; an index of another version is
/// deleted and built again.
const VERSION: i32 = 1;

const SCHEMA: &str = "
CREATE TABLE file (
    mind TEXT NOT NULL,
    name TEXT NOT NULL,
    mtime INTEGER NOT NULL,
    size INTEGER NOT NULL,
    ino INTEGER NOT NULL,
    -- 0: indexed; 1: does not parse; 2: another file holds its id.
    state INTEGER NOT NULL,
    PRIMARY KEY (mind, name)
);
CREATE TABLE memory (
    rowid INTEGER PRIMARY KEY,
    mind TEXT NOT NULL,
    id TEXT NOT NULL,
    name TEXT NOT NULL,
    text TEXT NOT NULL,
    changed INTEGER NOT NULL,
    UNIQUE (mind, id),
    UNIQUE (mind, name)
);
CREATE VIRTUAL TABLE fts USING fts5(content, tokenize = 'unicode61 remove_diacritics 0');
";

/// What the index made of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileState {
    Indexed,
    /// It does not parse.
    Unreadable,
    /// Another file in the mind holds its id.
    Duplicate,
}

impl ToSql for FileState {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        let n: i64 = match self {
            Self::Indexed => 0,
            Self::Unreadable => 1,
            Self::Duplicate => 2,
        };
        Ok(n.into())
    }
}

impl FromSql for FileState {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_i64()? {
            0 => Ok(Self::Indexed),
            1 => Ok(Self::Unreadable),
            2 => Ok(Self::Duplicate),
            n => Err(FromSqlError::OutOfRange(n)),
        }
    }
}

/// A memory and the name of the file that holds it.
pub struct Found {
    pub name: String,
    pub memory: Memory,
}

pub struct Index {
    path: PathBuf,
    conn: Connection,
    ino: u64,
}

fn sql(e: rusqlite::Error) -> io::Error {
    io::Error::other(e)
}

/// A file's stamp: when a stamp changes, the file is read again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    mtime: i64,
    size: i64,
    ino: i64,
}

impl Stamp {
    fn of(path: &Path, meta: &fs::Metadata) -> io::Result<Self> {
        // Nanoseconds since 1970, saturating past the year 2262, the last
        // that i64 nanoseconds hold.
        let mtime = match meta.modified()?.duration_since(std::time::UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
            Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |n| -n),
        };
        Ok(Self {
            mtime,
            size: meta.len().cast_signed(),
            ino: botd_os::private::file_id(path)?.cast_signed(),
        })
    }
}

impl Index {
    /// Opens the index at `path`, building it anew when it is missing, of
    /// another version or unreadable.
    pub fn open(path: &Path) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            crate::private_dir(dir)?;
        }
        if let Ok(Some(index)) = Self::open_current(path) {
            return Ok(index);
        }
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            match fs::remove_file(PathBuf::from(name)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        let conn = Connection::open(path).map_err(sql)?;
        conn.execute_batch(SCHEMA).map_err(sql)?;
        conn.pragma_update(None, "user_version", VERSION)
            .map_err(sql)?;
        let ino = botd_os::private::file_id(path)?;
        Ok(Self {
            path: path.to_owned(),
            conn,
            ino,
        })
    }

    fn open_current(path: &Path) -> io::Result<Option<Self>> {
        let Ok(ino) = botd_os::private::file_id(path) else {
            return Ok(None);
        };
        let conn = Connection::open(path).map_err(sql)?;
        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(sql)?;
        Ok((version == VERSION).then(|| Self {
            path: path.to_owned(),
            conn,
            ino,
        }))
    }

    /// Opens the index again when its file was deleted or replaced.
    pub fn reopen_if_gone(&mut self) -> io::Result<()> {
        if botd_os::private::file_id(&self.path).is_ok_and(|ino| ino == self.ino) {
            return Ok(());
        }
        *self = Self::open(&self.path)?;
        Ok(())
    }

    /// Brings one mind up to date with its folder: files added, changed or
    /// removed since the last call. A file that does not parse, or whose id
    /// another file in the mind holds, is skipped and named in the log once.
    pub fn sync(&mut self, minds: &Path, mind: &Mind) -> io::Result<()> {
        let dir = minds.join(mind.as_str());
        let disk = memory_files(&dir)?;

        let tx = self.conn.transaction().map_err(sql)?;
        let indexed: HashMap<String, (Stamp, FileState)> = {
            let mut query = tx
                .prepare("SELECT name, mtime, size, ino, state FROM file WHERE mind = ?1")
                .map_err(sql)?;
            query
                .query_map([mind.as_str()], |row| {
                    Ok((
                        row.get(0)?,
                        (
                            Stamp {
                                mtime: row.get(1)?,
                                size: row.get(2)?,
                                ino: row.get(3)?,
                            },
                            row.get(4)?,
                        ),
                    ))
                })
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?
        };
        for name in indexed.keys().filter(|name| !disk.contains_key(*name)) {
            remove_memory(&tx, mind, name)?;
            tx.execute(
                "DELETE FROM file WHERE mind = ?1 AND name = ?2",
                params![mind.as_str(), name],
            )
            .map_err(sql)?;
        }
        let mut changed: Vec<(&String, Stamp, bool)> = disk
            .iter()
            .filter_map(|(name, stamp)| match indexed.get(name) {
                Some((old, state)) if old == stamp => {
                    (*state == FileState::Duplicate).then_some((name, *stamp, false))
                }
                _ => Some((name, *stamp, true)),
            })
            .collect();
        // Files that changed go before duplicates being retried, so a kept
        // copy that changed stays kept. Every old row goes first, so an id a
        // changed file let go of is free for the duplicate that waits on it,
        // in this same call.
        changed.sort_by(|a, b| (!a.2, a.0).cmp(&(!b.2, b.0)));
        for (name, ..) in &changed {
            remove_memory(&tx, mind, name)?;
        }
        for (name, stamp, is_new) in changed {
            let state = index_file(&tx, &dir, mind, name, stamp, is_new)?;
            tx.execute(
                "INSERT OR REPLACE INTO file (mind, name, mtime, size, ino, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    mind.as_str(),
                    name,
                    stamp.mtime,
                    stamp.size,
                    stamp.ino,
                    state
                ],
            )
            .map_err(sql)?;
        }
        tx.commit().map_err(sql)
    }

    /// Every memory in these minds.
    pub fn memories(&self, minds: &[&Mind]) -> io::Result<Vec<Memory>> {
        let mut query = self
            .conn
            .prepare("SELECT name, text, changed FROM memory WHERE mind = ?1")
            .map_err(sql)?;
        let mut out = Vec::new();
        for mind in minds {
            let rows = query
                .query_map([mind.as_str()], |row| found(mind, row))
                .map_err(sql)?;
            for row in rows {
                out.extend(row.map_err(sql)?.map(|f| f.memory));
            }
        }
        Ok(out)
    }

    /// One memory of a mind, by id.
    pub fn memory(&self, mind: &Mind, id: Uuid) -> io::Result<Option<Found>> {
        self.conn
            .query_row(
                "SELECT name, text, changed FROM memory WHERE mind = ?1 AND id = ?2",
                params![mind.as_str(), id.to_string()],
                |row| found(mind, row),
            )
            .optional()
            .map(Option::flatten)
            .map_err(sql)
    }

    /// The memories in these minds that hold any of `words`, with their
    /// BM25 relevance, higher is better.
    pub fn search(&self, minds: &[&Mind], words: &[String]) -> io::Result<Vec<Hit>> {
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let expression = words
            .iter()
            .map(|w| format!("\"{w}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut query = self
            .conn
            .prepare(
                "SELECT m.id, bm25(fts, 1.0) FROM fts JOIN memory m ON m.rowid = fts.rowid
                 WHERE fts MATCH ?1 AND m.mind = ?2",
            )
            .map_err(sql)?;
        let mut out = Vec::new();
        for mind in minds {
            let rows = query
                .query_map(params![expression, mind.as_str()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
                })
                .map_err(sql)?;
            for row in rows {
                let (id, score) = row.map_err(sql)?;
                if let Ok(id) = Uuid::parse_str(&id) {
                    out.push(Hit {
                        mind: (*mind).clone(),
                        id,
                        relevance: -score,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Each indexed file of a mind, by name, with its text.
    pub fn files(&self, mind: &Mind) -> io::Result<Vec<(String, String)>> {
        let mut query = self
            .conn
            .prepare("SELECT name, text FROM memory WHERE mind = ?1 ORDER BY name")
            .map_err(sql)?;
        query
            .query_map([mind.as_str()], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)
    }
}

/// A memory row as the memory its text holds. The text parsed when it was
/// indexed, so `None` only if the parser changed since.
fn found(mind: &Mind, row: &Row<'_>) -> rusqlite::Result<Option<Found>> {
    let name: String = row.get(0)?;
    let text: String = row.get(1)?;
    let changed = times::from_nanos(row.get(2)?);
    Ok(MemoryFile::parse(&text)
        .and_then(|f| f.memory(mind, &name, changed))
        .ok()
        .map(|memory| Found { name, memory }))
}

/// Reads one file into the index, and answers its state.
fn index_file(
    tx: &rusqlite::Transaction<'_>,
    dir: &Path,
    mind: &Mind,
    name: &str,
    stamp: Stamp,
    is_new: bool,
) -> io::Result<FileState> {
    let path = dir.join(name);
    let read = fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| String::from_utf8(bytes).map_err(|_| "The file is not UTF-8.".to_owned()))
        .and_then(|text| {
            let changed = times::from_nanos(stamp.mtime);
            let file = MemoryFile::parse(&text).map_err(|e| e.0)?;
            let memory = file.memory(mind, name, changed).map_err(|e| e.0)?;
            Ok((text, memory))
        });
    Ok(match read {
        Err(message) => {
            if is_new {
                eprintln!("botmemd: skipped {}: {message}", path.display());
            }
            FileState::Unreadable
        }
        Ok((text, memory)) => {
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO memory (mind, id, name, text, changed)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        mind.as_str(),
                        memory.id.to_string(),
                        name,
                        text,
                        stamp.mtime
                    ],
                )
                .map_err(sql)?;
            if inserted == 0 {
                if is_new {
                    eprintln!(
                        "botmemd: skipped {}: another file in the mind has id {}.",
                        path.display(),
                        memory.id
                    );
                }
                FileState::Duplicate
            } else {
                tx.execute(
                    "INSERT INTO fts (rowid, content) VALUES (?1, ?2)",
                    params![tx.last_insert_rowid(), memory.content],
                )
                .map_err(sql)?;
                FileState::Indexed
            }
        }
    })
}

/// The memory files in a mind's folder, with their stamps: every `.md`
/// file at its top level whose name does not start with a dot.
fn memory_files(dir: &Path) -> io::Result<HashMap<String, Stamp>> {
    let mut files = HashMap::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(files),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !is_md(&name) {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::metadata(&path)
            && meta.is_file()
            && let Ok(stamp) = Stamp::of(&path, &meta)
        {
            files.insert(name, stamp);
        }
    }
    Ok(files)
}

/// Whether a file name ends in `.md`, in any case.
pub fn is_md(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn remove_memory(tx: &rusqlite::Transaction<'_>, mind: &Mind, name: &str) -> io::Result<()> {
    let rowid: Option<i64> = tx
        .query_row(
            "SELECT rowid FROM memory WHERE mind = ?1 AND name = ?2",
            params![mind.as_str(), name],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    if let Some(rowid) = rowid {
        tx.execute("DELETE FROM fts WHERE rowid = ?1", [rowid])
            .map_err(sql)?;
        tx.execute("DELETE FROM memory WHERE rowid = ?1", [rowid])
            .map_err(sql)?;
    }
    Ok(())
}
