//! Final local owner decisions on verified peer submissions. This is a
//! blocking, private journal. A recorded approval cannot dispatch work.
mod worker;
pub(in crate::links) use worker::check_summary;
pub use worker::{ResultOffer, WorkerJob, WorkerOffer, WorkerRelease, WorkerStart, WorkerSummary};

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use botd_domain::federation::{Action, Authority, Delivery, Scope};
use botd_domain::{Address, CommandId, Origin, TaskId, Timestamp};
use botd_engine::{Engine, PeerBinding, PeerError, PeerTask};
use rustix::fs::{Mode, OFlags, open, openat};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use uuid::Uuid;

use super::transport::{Handoff, Review, now};
use super::{Binding, invalid, private, replace_checked};

const FILE: &str = "decisions.json";
const LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    binding: PeerBinding,
    task: TaskId,
    issuer: Uuid,
    command: CommandId,
    scope: Scope,
    parent: Option<TaskId>,
    /// SHA-256 over the compact JSON array [title, brief], in UTF-8.
    work_sha256: [u8; 32],
    owner: Address,
    at: Timestamp,
    approved: bool,
    review: CommandId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    start: Option<worker::Reservation>,
}

fn work_digest(request: &PeerTask) -> io::Result<[u8; 32]> {
    let text = serde_json::to_vec(&(&request.title, &request.brief))?;
    Ok(Sha256::digest(text).into())
}

impl Entry {
    fn validate(&self, local: &Binding) -> io::Result<()> {
        let delivery = Delivery {
            issuer: self.issuer,
            command: self.command,
        };
        if self.binding.receiver_key != local.key
            || self.binding.sender_key == local.key
            || self.binding.sender_key == [0; 32]
            || self.binding.enrollment.is_nil()
            || self.command.as_uuid().is_nil()
            || self.task != PeerTask::task_id_for(delivery)
            || self.scope.action != Action::HandOff
            || self
                .scope
                .validate_path(
                    self.issuer,
                    self.scope.person.address.daemon_name(),
                    local.issuer,
                    &local.name,
                )
                .is_err()
            || self.parent.is_some_and(|id| id.as_uuid().is_nil())
            || self.owner.is_daemon()
            || self.owner.daemon_name() != &local.name
            || self.at.0 < 0
            || self.review.as_uuid().is_nil()
            || self.start.as_ref().is_some_and(|r| {
                !self.approved
                    || self.parent.is_none()
                    || r.id.as_uuid().is_nil()
                    || r.at.0 < self.at.0
                    || r.release.as_ref().is_some_and(|release| {
                        release.id.as_uuid().is_nil() || release.at.0 < r.at.0
                    })
            })
        {
            return Err(invalid("invalid peer decision"));
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u8,
    local: Binding,
    entries: Vec<Entry>,
}

impl State {
    fn validate(&self, local: &Binding) -> io::Result<()> {
        if self.version != 1 || self.local != *local || !local.valid() {
            return Err(invalid("wrong decision journal identity or format"));
        }
        let mut tasks = HashSet::new();
        let mut reviews = HashSet::new();
        for entry in &self.entries {
            entry.validate(local)?;
            if !tasks.insert(entry.task)
                || !reviews.insert(entry.review)
                || entry.start.as_ref().is_some_and(|start| {
                    !reviews.insert(start.id)
                        || start
                            .release
                            .as_ref()
                            .is_some_and(|release| !reviews.insert(release.id))
                })
            {
                return Err(invalid("duplicate peer decision"));
            }
        }
        Ok(())
    }
}

/// One writer per dedicated directory. Reopen after an uncertain write.
pub struct Decisions {
    directory: File,
    instance: std::sync::Arc<()>,
    state: State,
    healthy: bool,
    pub(super) history_only: bool,
}

/// Historical intent. This contains neither the task content nor any capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Recorded {
    pub review: CommandId,
    pub approved: bool,
    pub at: Timestamp,
}

impl Decisions {
    pub(super) fn local(&self) -> &Binding {
        &self.state.local
    }

    pub(super) fn recorded(&self, task: TaskId, owner: &Address) -> io::Result<Option<Recorded>> {
        Ok(self
            .entries()?
            .iter()
            .find(|e| e.task == task && e.owner == *owner)
            .map(|e| Recorded {
                review: e.review,
                approved: e.approved,
                at: e.at,
            }))
    }

    pub(super) fn bound_to(&self, request: &PeerTask) -> bool {
        let target = &request.scope.recipient;
        let local = &self.state.local;
        target.principal.issuer == local.issuer
            && target.address.daemon_name() == &local.name
            && request.binding.is_some_and(|b| b.receiver_key == local.key)
    }

    pub fn open(directory: &Path, local: &Authority) -> io::Result<Self> {
        Self::load(directory, local, false)
    }

    /// Recover an existing journal using the configured daemon name and
    /// independently supplied receiver pins. Never initialize a missing file.
    pub fn open_history(
        directory: &Path,
        config: &botd_config::Config,
        issuer: Uuid,
        key_fingerprint: [u8; 32],
    ) -> io::Result<Self> {
        let authority = Authority {
            issuer,
            key_fingerprint,
            name: crate::info::identity(config).daemon().clone(),
        };
        Self::load(directory, &authority, true)
    }

    fn load(directory: &Path, local: &Authority, history_only: bool) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let directory = File::from(open(directory, flags | OFlags::DIRECTORY, Mode::empty())?);
        Self::from_directory(directory, local, history_only)
    }

    pub(super) fn open_child(root: &File, local: &Authority) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY;
        let child = File::from(openat(root, "decisions", flags, Mode::empty())?);
        Self::from_directory(child, local, false)
    }

    fn from_directory(directory: File, local: &Authority, history_only: bool) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        private(&directory, true)?;
        if directory.metadata()?.mode() & 0o7777 != 0o700 {
            return Err(invalid("peer decision directory requires mode 0700"));
        }
        directory.try_lock()?;
        let local = Binding::from(local);
        let state = match openat(&directory, FILE, flags | OFlags::NONBLOCK, Mode::empty()) {
            Ok(fd) => {
                let file = File::from(fd);
                private(&file, false)?;
                let mut bytes = Vec::new();
                file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
                if bytes.len() > LIMIT {
                    return Err(invalid("oversized peer decision journal"));
                }
                let state: State = serde_json::from_slice(&bytes)
                    .map_err(|_| invalid("invalid peer decision journal"))?;
                // Reject omitted optional fields and positional encodings.
                if serde_json::to_vec(&state)? != bytes {
                    return Err(invalid("noncanonical peer decision journal"));
                }
                state
            }
            Err(rustix::io::Errno::NOENT) if !history_only => State {
                version: 1,
                local: local.clone(),
                entries: Vec::new(),
            },
            Err(error) => return Err(error.into()),
        };
        state.validate(&local)?;
        Ok(Self {
            directory,
            state,
            healthy: true,
            instance: std::sync::Arc::default(),
            history_only,
        })
    }

    fn entries(&self) -> io::Result<&[Entry]> {
        if !self.healthy {
            return Err(invalid("reopen peer decisions after uncertain write"));
        }
        Ok(&self.state.entries)
    }

    /// The service must authenticate the owner and verify the reviewed work.
    pub fn record(
        &mut self,
        staged: &Review,
        owner: &Address,
        review: CommandId,
        approved: bool,
        until: std::time::Instant,
    ) -> io::Result<()> {
        let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
        if self.history_only {
            return Err(refused());
        }
        let request = staged.request().map_err(|_| refused())?;
        let at = now()?;
        let task = request.task_id();
        if self.entries()?.iter().any(|e| {
            e.task == task
                || e.review == review
                || e.start.as_ref().is_some_and(|s| {
                    s.id == review || s.release.as_ref().is_some_and(|r| r.id == review)
                })
        }) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let work = Handoff {
            parent: request.parent,
            title: request.title.clone(),
            brief: request.brief.clone(),
        };
        work.validate()?;
        let entry = Entry {
            binding: request
                .binding
                .ok_or_else(|| invalid("missing peer binding"))?,
            task,
            issuer: request.delivery.issuer,
            command: request.delivery.command,
            scope: request.scope.clone(),
            parent: request.parent,
            work_sha256: work_digest(request)?,
            owner: owner.clone(),
            at,
            approved,
            review,
            start: None,
        };
        entry.validate(&self.state.local)?;
        let mut next = self.state.clone();
        next.entries.push(entry);
        self.persist(next, staged, until)
    }

    fn persist(
        &mut self,
        next: State,
        staged: &Review,
        until: std::time::Instant,
    ) -> io::Result<()> {
        let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
        let bytes = serde_json::to_vec(&next)?;
        if bytes.len() > LIMIT {
            return Err(invalid("peer decision journal full"));
        }
        // No storage failure before publication can make the old journal stale.
        // Once rename succeeds, fail closed until the directory sync succeeds.
        replace_checked(&self.directory, FILE, &bytes, |publish| {
            staged
                .with_current(|| {
                    if std::time::Instant::now() >= until {
                        return Err(refused());
                    }
                    publish()?;
                    self.healthy = false;
                    Ok(())
                })
                .map_err(|_| refused())?
        })
        .inspect_err(|_| {
            if !self.healthy {
                // An uncertain directory sync invalidates outstanding starts.
                self.instance = std::sync::Arc::default();
            }
        })?;
        self.state = next;
        self.healthy = true;
        Ok(())
    }

    /// Compare one live queue review with an exact local approval. The caller
    /// supplies the authenticated operator. Success is only a snapshot and
    /// cannot release work, disclose a result or replace a new permission check.
    pub async fn check_approval(
        &self,
        engine: &Engine,
        by: &Origin,
        task: TaskId,
        decision: CommandId,
        review: Review,
    ) -> Result<(), PeerError> {
        self.match_approval(engine, by, task, decision, &review)
            .await
    }

    async fn match_approval(
        &self,
        engine: &Engine,
        by: &Origin,
        task: TaskId,
        decision: CommandId,
        review: &Review,
    ) -> Result<(), PeerError> {
        let check = async {
            if self.history_only {
                return Err(PeerError::Unavailable);
            }
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                review.refresh(engine, by),
            )
            .await
            .map_err(|_| PeerError::Unavailable)??;
            self.match_record(by, task, decision, review)
        };
        check
            .await
            .inspect(|()| tracing::info!(%task, %decision, "peer approval matched"))
            .inspect_err(
                |reason| tracing::warn!(%task, %decision, ?reason, "peer approval check refused"),
            )
    }

    // Caller verifies the engine, origin and durable queue before entering
    // the journal's critical section. Recheck live authority under the lock.
    fn match_record(
        &self,
        by: &Origin,
        task: TaskId,
        decision: CommandId,
        review: &Review,
    ) -> Result<(), PeerError> {
        if self.history_only {
            return Err(PeerError::Unavailable);
        }
        let request = review.request()?;
        let entry = self
            .entries()
            .map_err(|_| PeerError::Unavailable)?
            .iter()
            .find(|entry| entry.task == task)
            .ok_or(PeerError::Conflict)?;
        if !entry.approved
            || entry.review != decision
            || entry.owner != *by.author()
            || !self.bound_to(request)
            || request.task_id() != task
            || request.binding != Some(entry.binding)
            || request.delivery.issuer != entry.issuer
            || request.delivery.command != entry.command
            || request.scope != entry.scope
            || request.parent != entry.parent
            || work_digest(request).map_err(|_| PeerError::Unavailable)? != entry.work_sha256
        {
            return Err(PeerError::Conflict);
        }
        review.with_current(|| ())
    }

    /// Historical status only. Never treat this as permission to execute.
    pub fn decision(&self, task: TaskId) -> io::Result<Option<bool>> {
        Ok(self
            .entries()?
            .iter()
            .find(|e| e.task == task)
            .map(|e| e.approved))
    }
}
