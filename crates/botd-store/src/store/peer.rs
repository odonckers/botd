//! A peer task's immutable identity and the local receipt it owns.
//! Acquire authorization after the writer lock. Recheck before disclosure.
use std::fmt;

use botd_domain::federation::{Action, Delivery, Denial, Scope, Subject};
use botd_domain::{
    BotEngineCommand, BotEvent, BotId, BotStream, CommandId, Event, Hops, Origin, Sequence,
    StreamId, TaskId, Via,
};
use uuid::Uuid;

use super::{Store, commit_batch};
use crate::codec::{json, params, parse};
use crate::{Batch, CommitError, Committed, Decision, Outcome, StoreError, read};

/// Historical receiver-side evidence. Never sufficient to authorize work.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerBinding {
    pub sender_key: [u8; 32],
    pub receiver_key: [u8; 32],
    pub enrollment: Uuid,
    pub revision: std::num::NonZeroU64,
}

impl PeerBinding {
    fn valid(self) -> bool {
        !self.enrollment.is_nil()
            && self.sender_key != [0; 32]
            && self.receiver_key != [0; 32]
            && self.sender_key != self.receiver_key
    }
}

#[derive(serde::Deserialize)]
struct Recorded(
    u8,
    Scope,
    Option<TaskId>,
    String,
    String,
    #[serde(default)] Option<PeerBinding>,
);

/// One admitted handoff. Reconstruct only from the resolved scope, never a
/// claimed local command, task, stream or parent supplied by the remote host.
#[derive(Clone)]
pub struct PeerTask {
    /// Absent only on historical version 1 records.
    pub binding: Option<PeerBinding>,
    pub delivery: Delivery,
    pub scope: Scope,
    pub parent: Option<TaskId>,
    pub title: String,
    pub brief: String,
}

impl PeerTask {
    fn derive(delivery: Delivery, namespace: u128) -> Uuid {
        let mut key = [0; 32];
        key[..16].copy_from_slice(delivery.issuer.as_bytes());
        key[16..].copy_from_slice(delivery.command.as_uuid().as_bytes());
        Uuid::new_v5(&Uuid::from_u128(namespace), &key)
    }

    pub fn local_command(&self) -> CommandId {
        CommandId::from_uuid(Self::derive(
            self.delivery,
            0x626f_7464_7065_6572_8000_0000_0000_0001,
        ))
    }

    pub fn task_id(&self) -> TaskId {
        Self::task_id_for(self.delivery)
    }

    /// Correlate a receipt with a sent command. This grants no authority.
    pub fn task_id_for(delivery: Delivery) -> TaskId {
        TaskId::from_uuid(Self::derive(
            delivery,
            0x626f_7464_7065_6572_8000_0000_0000_0002,
        ))
    }

    fn decode(delivery: Delivery, body: &str) -> Result<Self, StoreError> {
        let invalid = || StoreError::corrupt("inconsistent peer task source");
        let Recorded(version, scope, parent, title, brief, binding) =
            serde_json::from_str(body).map_err(|_| invalid())?;
        let request = Self {
            binding,
            delivery,
            scope,
            parent,
            title,
            brief,
        };
        if !matches!((version, binding), (1, None) | (2, Some(_)))
            || binding.is_some_and(|b| !b.valid())
            || request.canonical()? != body
        {
            return Err(invalid());
        }
        Ok(request)
    }

    fn canonical(&self) -> Result<String, StoreError> {
        match self.binding {
            Some(binding) => json(&(
                2_u8,
                &self.scope,
                self.parent,
                &self.title,
                &self.brief,
                binding,
            )),
            None => json(&(1_u8, &self.scope, self.parent, &self.title, &self.brief)),
        }
    }

    fn check(&self, state: &BotStream, batch: &Batch<BotEvent>) -> Result<(), PeerCommitError> {
        self.check_origin(state.id(), &batch.origin)?;
        if !self.binding.is_some_and(PeerBinding::valid) || batch.command != self.local_command() {
            return Err(PeerCommitError::Invalid);
        }
        Ok(())
    }

    fn check_origin(&self, bot: BotId, origin: &Origin) -> Result<(), PeerCommitError> {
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
            || scope.recipient.principal.subject != Subject::Bot(bot)
            || !origin.author().is_daemon()
            || origin.author().daemon_name() != target
            || !matches!(origin.via(), Via::Daemon)
            || origin.on_behalf_of() != chain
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
    /// Local audit detail. Never report this reason to the remote caller.
    Denied(Denial),
    /// A delivery key was reused with different content, or a local id is occupied.
    Conflict,
    /// Invalid path, local decision or recipient.
    Invalid,
    Commit(CommitError),
}

impl fmt::Display for PeerCommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Denied(_) => f.write_str("peer task denied"),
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
    /// Acquire current enrollment and policy guards without blocking after the
    /// database writer lock. Check the authenticated frame, exact request and
    /// current time under those guards at entry and before commit. A duplicate
    /// returns the supplied stream unchanged, as in [`Self::commit`].
    pub fn commit_peer_task<G>(
        &mut self,
        request: &PeerTask,
        state: BotStream,
        batch: Batch<BotEvent>,
        acquire: impl FnOnce() -> Result<G, Denial>,
        check: impl Fn(&G, &PeerTask) -> Result<(), Denial>,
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
        let guard = acquire().map_err(PeerCommitError::Denied)?;
        check(&guard, request).map_err(PeerCommitError::Denied)?;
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
            check(&guard, request).map_err(PeerCommitError::Denied)?;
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
        let mut committed = commit_batch(&mut tx, &self.sink, state, batch)?;
        let hops = u32::try_from(request.scope.bots.len()).map_err(|_| PeerCommitError::Invalid)?;
        committed
            .state
            .bind_peer_task(request.task_id(), request.local_command(), Hops::new(hops))
            .map_err(|_| PeerCommitError::Invalid)?;
        let inserted = tx.query_one(
            "INSERT INTO peer_receipts (issuer,remote_command,local_command,task_id,request)
             VALUES ($1,$2,$3,$4,$5)
             RETURNING issuer = $1 AND remote_command = $2 AND local_command = $3
                       AND task_id = $4 AND request = $5",
            params![issuer, remote, local, task, body],
        )?;
        if !inserted.try_get::<_, bool>(0)? {
            return Err(StoreError::corrupt("peer receipt changed during insert").into());
        }
        check(&guard, request).map_err(PeerCommitError::Denied)?;
        tx.commit()?;
        Ok(committed)
    }
}

/// Historical attribution only. Reauthorize against the current route before use.
#[derive(Debug, Eq, PartialEq)]
pub struct PeerSource {
    /// Absent only on historical version 1 records.
    pub binding: Option<PeerBinding>,
    pub delivery: Delivery,
    pub scope: Scope,
    /// Qualified by the sender in delivery. Never a local parent.
    pub parent: Option<TaskId>,
    pub hops: Hops,
}

impl Store {
    /// Resolve known peer work. Missing evidence cannot turn it into local work.
    pub fn peer_source(
        &mut self,
        command: CommandId,
        bot: BotId,
        task: TaskId,
    ) -> Result<PeerSource, StoreError> {
        let invalid = || StoreError::corrupt("inconsistent peer task source");
        self.read(|reader| {
            let row = reader
                .tx
                .query_opt(
                    "SELECT issuer, remote_command, request, task_id FROM peer_receipts
                 WHERE local_command = $1",
                    params![command.to_string()],
                )?
                .ok_or_else(invalid)?;
            let delivery = Delivery {
                issuer: parse(&row, 0)?,
                command: parse(&row, 1)?,
            };
            let request = PeerTask::decode(delivery, row.try_get(2)?)?;
            if request.local_command() != command
                || request.task_id() != task
                || row.try_get::<_, &str>(3)? != task.to_string()
            {
                return Err(invalid());
            }
            let receipt = reader.receipt(command)?.ok_or_else(invalid)?;
            let Outcome::Accepted { events } = receipt.outcome else {
                return Err(invalid());
            };
            if receipt.stream != StreamId::Bot(bot)
                || events.start.0.checked_add(1) != Some(events.end.0)
            {
                return Err(invalid());
            }
            let before = Sequence(events.start.0.checked_sub(1).ok_or_else(invalid)?);
            let record = reader
                .events_after(Some(before), 1)?
                .pop()
                .ok_or_else(invalid)?;
            request
                .check_origin(bot, record.origin.as_ref().ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            let expected = BotEvent::TaskSubmitted {
                task,
                title: request.title,
                brief: request.brief,
                project: None,
            };
            if record.sequence != events.start
                || record.command != command
                || record.recorded_at != receipt.recorded_at
                || record.event
                    != (Event::Bot {
                        bot,
                        event: expected,
                    })
            {
                return Err(invalid());
            }
            let hops = Hops::new(u32::try_from(request.scope.bots.len()).map_err(|_| invalid())?);
            Ok(PeerSource {
                binding: request.binding,
                delivery,
                scope: request.scope,
                parent: request.parent,
                hops,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use botd_domain::federation::{Actor, Principal};
    use botd_domain::{Address, DaemonName};

    #[test]
    fn legacy_receipts_recover_without_inventing_an_enrollment() {
        let delivery = Delivery {
            issuer: Uuid::from_u128(1),
            command: CommandId::from_u128(2),
        };
        let actor = |home: &str, name, issuer, subject| Actor {
            principal: Principal { issuer, subject },
            address: Address::new(name, &DaemonName::new(home).unwrap()).unwrap(),
        };
        let scope = Scope {
            person: actor(
                "mac",
                "ana",
                delivery.issuer,
                Subject::Person(Uuid::from_u128(3)),
            ),
            bots: vec![actor(
                "mac",
                "chief",
                delivery.issuer,
                Subject::Bot(BotId::from_u128(4)),
            )],
            recipient: actor(
                "nas",
                "build",
                Uuid::from_u128(5),
                Subject::Bot(BotId::from_u128(6)),
            ),
            action: Action::HandOff,
        };
        let legacy = json(&(1_u8, &scope, None::<TaskId>, "Build", "Run checks")).unwrap();
        let restored = PeerTask::decode(delivery, &legacy).unwrap();
        assert_eq!(restored.binding, None);
        assert_eq!(restored.scope, scope);
        assert_eq!(restored.canonical().unwrap(), legacy);
        for corrupt in [
            legacy.replacen("[1,", "[2,", 1),
            legacy.replacen("[1,", "[3,", 1),
            format!("{},null]", legacy.trim_end_matches(']')),
        ] {
            assert!(PeerTask::decode(delivery, &corrupt).is_err());
        }
    }
}
