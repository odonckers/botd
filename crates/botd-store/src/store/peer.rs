//! A peer task's immutable identity and the local receipt it owns.
//! The caller holds the authorization guards through commit and disclosure.
use std::fmt;

use botd_domain::federation::{Action, Delivery, Scope, Subject};
use botd_domain::{BotEngineCommand, BotEvent, BotStream, CommandId, StreamId, TaskId, Via};
use uuid::Uuid;

use super::{Store, commit_batch};
use crate::codec::{json, params};
use crate::{Batch, CommitError, Committed, Decision, Outcome, StoreError, read};

/// One admitted handoff. Reconstruct only from the resolved scope, never a
/// claimed local command, task, stream or parent supplied by the remote host.
#[derive(Clone)]
pub struct PeerTask {
    pub delivery: Delivery,
    pub scope: Scope,
    pub parent: Option<TaskId>,
    pub title: String,
    pub brief: String,
}

impl PeerTask {
    fn derive(&self, namespace: u128) -> Uuid {
        let mut key = [0; 32];
        key[..16].copy_from_slice(self.delivery.issuer.as_bytes());
        key[16..].copy_from_slice(self.delivery.command.as_uuid().as_bytes());
        Uuid::new_v5(&Uuid::from_u128(namespace), &key)
    }

    pub fn local_command(&self) -> CommandId {
        CommandId::from_uuid(self.derive(0x626f_7464_7065_6572_8000_0000_0000_0001))
    }

    pub fn task_id(&self) -> TaskId {
        TaskId::from_uuid(self.derive(0x626f_7464_7065_6572_8000_0000_0000_0002))
    }

    fn canonical(&self) -> Result<String, StoreError> {
        json(&(1_u8, &self.scope, self.parent, &self.title, &self.brief))
    }

    fn check(&self, state: &BotStream, batch: &Batch<BotEvent>) -> Result<(), PeerCommitError> {
        let scope = &self.scope;
        let target = scope.recipient.address.daemon_name();
        scope
            .validate_path(
                self.delivery.issuer,
                scope.person.address.daemon_name(),
                scope.recipient.principal.issuer,
                target,
            )
            .map_err(|_| PeerCommitError::Invalid)?;
        let chain: Vec<_> = std::iter::once(&scope.person)
            .chain(&scope.bots)
            .map(|actor| actor.address.clone())
            .collect();
        if scope.action != Action::HandOff
            || self.delivery.command.as_uuid().is_nil()
            || self.title.trim().is_empty()
            || self.brief.trim().is_empty()
            || self.title.contains('\0')
            || self.brief.contains('\0')
            || self.title.chars().count() > botd_domain::TITLE_LIMIT
            || self.brief.chars().count() > botd_domain::TEXT_LIMIT
            || self.parent.is_some_and(|id| id.as_uuid().is_nil())
            || scope.recipient.principal.subject != Subject::Bot(state.id())
            || batch.command != self.local_command()
            || !batch.origin.author().is_daemon()
            || batch.origin.author().daemon_name() != target
            || !matches!(batch.origin.via(), Via::Daemon)
            || batch.origin.on_behalf_of() != chain
        {
            return Err(PeerCommitError::Invalid);
        }
        Ok(())
    }

    fn check_fresh(
        &self,
        state: &BotStream,
        batch: &Batch<BotEvent>,
    ) -> Result<(), PeerCommitError> {
        let bot = state.bot().ok_or(PeerCommitError::Invalid)?;
        if bot.name().as_str() != self.scope.recipient.address.name()
            || bot.tasks().contains_key(&self.task_id())
        {
            return Err(PeerCommitError::Invalid);
        }
        let command = BotEngineCommand::SubmitTask {
            task: self.task_id(),
            title: self.title.clone(),
            brief: self.brief.clone(),
            project: None,
            after: Vec::new(),
        };
        let expected = state
            .decide(&command)
            .map_err(|_| PeerCommitError::Invalid)?;
        let Decision::Accept { events, effects } = &batch.decision else {
            return Err(PeerCommitError::Invalid);
        };
        if expected.is_empty()
            || *events != expected
            || effects.iter().any(|effect| effect.origin != batch.origin)
        {
            return Err(PeerCommitError::Invalid);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum PeerCommitError {
    /// A delivery key was reused with different content, or a local id is occupied.
    Conflict,
    /// Invalid path, local decision or recipient.
    Invalid,
    Commit(CommitError),
}

impl fmt::Display for PeerCommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => f.write_str("peer delivery conflicts with an existing receipt"),
            Self::Invalid => f.write_str("invalid peer task submission"),
            Self::Commit(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for PeerCommitError {}
impl From<CommitError> for PeerCommitError {
    fn from(error: CommitError) -> Self {
        Self::Commit(error)
    }
}
impl From<StoreError> for PeerCommitError {
    fn from(error: StoreError) -> Self {
        Self::Commit(CommitError::Storage(error))
    }
}
impl From<postgres::Error> for PeerCommitError {
    fn from(error: postgres::Error) -> Self {
        Self::from(StoreError::from(error))
    }
}

impl Store {
    /// Commit an admitted peer task with its origin mapping and effects.
    /// Hold the enrollment and policy guards through this call. A duplicate
    /// returns the supplied stream unchanged, as in [`Self::commit`].
    pub fn commit_peer_task(
        &mut self,
        request: &PeerTask,
        state: BotStream,
        batch: Batch<BotEvent>,
    ) -> Result<Committed<BotStream>, PeerCommitError> {
        request.check(&state, &batch)?;
        let issuer = request.delivery.issuer.to_string();
        let remote = request.delivery.command.to_string();
        let local = request.local_command().to_string();
        let task = request.task_id().to_string();
        let body = request.canonical()?;
        // Take the same writer lock as every ordinary commit before checking
        // either namespace. Never deduplicate on the recipient stream alone.
        let mut tx = self.conn.begin_write()?;
        if let Some(row) = tx.query_opt(
            "SELECT local_command, task_id, request FROM peer_receipts
             WHERE issuer = $1 AND remote_command = $2",
            params![issuer, remote],
        )? {
            if row.try_get::<_, &str>(2)? != body {
                return Err(PeerCommitError::Conflict);
            }
            let receipt = read::receipt(&mut tx, batch.command)?
                .ok_or_else(|| StoreError::corrupt("peer receipt missing local command"))?;
            if row.try_get::<_, &str>(0)? != local
                || row.try_get::<_, &str>(1)? != task
                || receipt.stream != StreamId::Bot(state.id())
                || !matches!(receipt.outcome, Outcome::Accepted { .. })
            {
                return Err(StoreError::corrupt("inconsistent peer receipt").into());
            }
            tx.commit()?;
            return Ok(Committed {
                state,
                outcome: receipt.outcome,
                duplicate: true,
            });
        }
        // An ordinary commit consumes a pending effect of the same id. A
        // peer request must never acknowledge unrelated local work.
        if read::receipt(&mut tx, batch.command)?.is_some()
            || tx
                .query_opt(
                    "SELECT 1 FROM pending_effects WHERE command_id = $1",
                    params![local],
                )?
                .is_some()
        {
            return Err(PeerCommitError::Conflict);
        }
        request.check_fresh(&state, &batch)?;
        let committed = commit_batch(&mut tx, &self.sink, state, batch)?;
        let inserted = tx.execute(
            "INSERT INTO peer_receipts (issuer,remote_command,local_command,task_id,request)
             VALUES ($1,$2,$3,$4,$5)",
            params![issuer, remote, local, task, body],
        )?;
        if inserted != 1 {
            return Err(StoreError::corrupt("peer receipt insert did not persist one row").into());
        }
        tx.commit()?;
        Ok(committed)
    }
}
