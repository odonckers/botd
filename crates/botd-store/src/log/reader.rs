//! The connections that read the activity log, and the transaction every
//! question runs in. The module docs in [`super`] say why it is shaped so.

use std::collections::HashSet;

use botd_domain::{ActivityAnswer, ActivityBound, ActivityQuery, ContentHash};
use postgres::error::SqlState;
use postgres::types::ToSql;
use postgres::{Client, IsolationLevel, Transaction};

use super::plan::{Params, Plan, instant};
use super::sql::{self, classify};
use super::{LogError, Pruned, STATEMENT_TIMEOUT_MS, Viewer};
use crate::attachments::Attachments;
use crate::codec::params;
use crate::connection::{self, begin_write};
use crate::error::{OpenError, StoreError};
use crate::meta::{check_not_newer, meta, read_log_id, schema_version, set_meta};
use crate::schema::{HARDENING, META_LOGIN_PASSWORD, SCHEMA_VERSION};
use crate::target::Target;

/// A connection that opens when it is first used and again when it closes.
struct Conn {
    target: Target,
    client: Option<Client>,
    /// What a failure to connect is called.
    failed: fn(StoreError) -> LogError,
}

impl Conn {
    fn client(&mut self) -> Result<&mut Client, LogError> {
        let client = match self.client.take() {
            Some(client) if !client.is_closed() => client,
            _ => connection::open(&self.target, None).map_err(self.failed)?,
        };
        Ok(self.client.insert(client))
    }

    /// Runs `f` in a read-only transaction, which always ends in a rollback.
    /// With `role`, the transaction becomes that role first: see the module
    /// docs.
    fn read<T>(
        &mut self,
        timeout_ms: u32,
        role: Option<&str>,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let mut tx = self
            .client()?
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()?;
        let answer = Self::run(&mut tx, timeout_ms, role, f);
        let ended = tx.rollback();
        let answer = answer?;
        ended?;
        Ok(answer)
    }

    fn run<T>(
        tx: &mut Transaction<'_>,
        timeout_ms: u32,
        role: Option<&str>,
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        // The role names are hex and a tag, made by botd, and quoted anyway.
        // The grant lives only in this transaction, which never commits.
        if let Some(role) = role {
            tx.batch_execute(&format!(
                "GRANT \"{role}\" TO CURRENT_USER WITH SET TRUE, INHERIT FALSE"
            ))?;
        }
        tx.batch_execute(&format!(
            "SET TRANSACTION READ ONLY;
             SET LOCAL statement_timeout = {timeout_ms};
             SET LOCAL TimeZone = 'UTC'"
        ))?;
        if let Some(role) = role {
            tx.batch_execute(&format!("SET LOCAL ROLE \"{role}\""))?;
        }
        f(tx)
    }
}

/// The login agents' questions use, as far as it could be made.
enum Agents {
    Ready(Box<Conn>),
    Unavailable(String),
}

/// Connections to the database that read the activity log.
///
/// A question takes `&mut self`, so one runs at a time: the caller keeps the
/// reader behind a lock, and a question that waits for another waits for at
/// most [`STATEMENT_TIMEOUT_MS`].
pub struct LogReader {
    /// The login botd runs with. It reads as the user and makes the roles.
    admin: Conn,
    agents: Agents,
    timeout_ms: u32,
}

impl LogReader {
    /// Opens the database `target` names, which [`Store::open`](crate::Store::open)
    /// has already made and migrated, makes the role agents log in as if
    /// the database lets botd, and opens no connection for agents until one
    /// asks.
    pub fn open(target: &Target) -> Result<Self, OpenError> {
        let mut client = connection::open(target, None)?;
        check_not_newer(&mut client)?;
        let schema = schema_version(&mut client)?;
        if schema != SCHEMA_VERSION {
            return Err(StoreError::other(format!(
                "the database has schema {schema}, not {SCHEMA_VERSION}; open it with Store::open first"
            ))
            .into());
        }
        read_log_id(&mut client)?;
        let agents = make_login(&mut client, target)?;
        Ok(Self {
            admin: Conn {
                target: target.clone(),
                client: Some(client),
                failed: LogError::from,
            },
            agents,
            timeout_ms: STATEMENT_TIMEOUT_MS,
        })
    }

    /// Sets how long a statement may run, in place of
    /// [`STATEMENT_TIMEOUT_MS`]. For a test that must not wait ten seconds.
    pub fn set_statement_timeout(&mut self, ms: u32) {
        self.timeout_ms = ms;
    }

    /// Answers `query` as `viewer`.
    pub fn query(
        &mut self,
        viewer: &Viewer,
        query: &ActivityQuery,
    ) -> Result<ActivityAnswer, LogError> {
        let plan = Plan::of(query)?;
        let run = |tx: &mut Transaction<'_>| sql::run(tx, &plan);
        match viewer {
            Viewer::Admin => self.admin.read(self.timeout_ms, None, run),
            Viewer::Bot { bot, oversees } => self.as_agent(
                "SELECT botd_ensure_bot_role($1, $2)",
                params![bot, oversees],
                run,
            ),
            Viewer::Session(thread) => {
                let id = thread.to_string();
                self.as_agent("SELECT botd_ensure_session_role($1)", params![id], run)
            }
        }
    }

    /// Makes the role for an agent, which creates what is missing and changes
    /// nothing when it is all there, and runs `f` as it on the login's
    /// connection.
    fn as_agent<T>(
        &mut self,
        make_role: &str,
        args: &[&(dyn ToSql + Sync)],
        f: impl FnOnce(&mut Transaction<'_>) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let login = match &mut self.agents {
            Agents::Ready(login) => login,
            Agents::Unavailable(why) => return Err(LogError::Unavailable(why.clone())),
        };
        let mut tx = self.admin.client()?.transaction()?;
        let role: String = tx.query_one(make_role, args)?.try_get(0)?;
        tx.commit()?;
        login.read(self.timeout_ms, Some(&role), f)
    }

    /// Deletes the steps recorded before `before`, and then the body files
    /// that no step left, and no event, names. Never deletes an event, and a
    /// span cut by the instant keeps whichever of its two rows is newer.
    ///
    /// A body file is named by its hash, so another step, or a file you
    /// attached, may be the same file. The file stays while a step or an
    /// event names it.
    ///
    /// The files the deleted steps linked are queued in the same transaction
    /// that deletes them, and every prune clears the queue, the ones an
    /// earlier prune left included. A file that cannot be removed, or a
    /// prune that ended before it got to the files, leaves them queued for
    /// the next.
    pub fn prune(
        &mut self,
        before: &ActivityBound,
        files: &Attachments,
    ) -> Result<Pruned, LogError> {
        let mut params = Params::default();
        let at = instant(before, &mut params);
        let mut tx = begin_write(self.admin.client()?)?;
        let removed: i64 = tx
            .query_one(&format!("SELECT botd_prune_steps({at})"), &params.refs())
            .map_err(|e| classify(e, ""))?
            .try_get(0)?;
        tx.commit()?;
        let (bodies, left) = self.remove_bodies(files)?;
        Ok(Pruned {
            steps: u64::try_from(removed).unwrap_or(0),
            bodies,
            left,
        })
    }

    /// Removes the queued body files that no step and no event names, and
    /// says how many it removed and how many it could not.
    ///
    /// The events are read first, outside the write lock, because they are
    /// the larger table. The steps are read under it, and the files go
    /// before it is released. A writer holds the lock from before it writes
    /// a body file until its step is committed, so a step that links a file
    /// is committed either before the check, which then keeps the file, or
    /// after the removal, when it writes the file again.
    fn remove_bodies(&mut self, files: &Attachments) -> Result<(u64, u64), LogError> {
        let admin = self.admin.client()?;
        let queued: bool = admin
            .query_one("SELECT EXISTS (SELECT 1 FROM botd_body_files)", &[])?
            .try_get(0)?;
        if !queued {
            return Ok((0, 0));
        }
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
        let queue: Vec<(String, bool)> = tx
            .query(
                "SELECT f.hash, EXISTS (SELECT 1 FROM steps WHERE body_attachment = f.hash)
                 FROM botd_body_files f",
                &[],
            )?
            .iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
            .collect::<Result<_, postgres::Error>>()?;
        let (mut removed, mut left) = (0, 0);
        let mut done = Vec::with_capacity(queue.len());
        for (hash, linked) in queue {
            // A file something names is not the prune's to remove.
            let file = match hash.parse::<ContentHash>() {
                Ok(file) if !linked && !named.contains(&hash) => file,
                _ => {
                    done.push(hash);
                    continue;
                }
            };
            match files.remove(&file) {
                Ok(was_there) => {
                    removed += u64::from(was_there);
                    done.push(hash);
                }
                Err(_) => left += 1,
            }
        }
        tx.execute(
            "DELETE FROM botd_body_files WHERE hash = ANY($1)",
            params![done],
        )?;
        tx.commit()?;
        Ok((removed, left))
    }
}

/// Makes the login agents use, and finds its password: the one the database
/// keeps in `meta`, or a new one. A database that does not let botd make
/// roles leaves the login unavailable and everything else working.
fn make_login(admin: &mut Client, target: &Target) -> Result<Agents, StoreError> {
    let mut tx = begin_write(admin)?;
    // The login's functions are the ones a reader must not call: be sure of
    // that before the login exists, whatever opened the database before.
    tx.batch_execute(HARDENING)?;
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
            Ok(Agents::Ready(Box::new(Conn {
                target: target.with_login(&name, &password),
                client: None,
                failed: |e| {
                    LogError::Unavailable(format!("the login for the activity log failed: {e}"))
                },
            })))
        }
        Err(why) => {
            // The password is not kept for a login that does not exist.
            tx.rollback()?;
            Ok(Agents::Unavailable(why))
        }
    }
}
