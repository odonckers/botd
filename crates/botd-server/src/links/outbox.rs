//! Durable owner-side handoffs. Opening, enqueueing and authorizing perform
//! blocking file operations. Keep the live policy stable through dispatch.
mod intake;
use super::transport::{Endpoint, Handoff, Remote, now};
use super::{Binding, invalid, private, replace_private};
use botd_domain::federation::{Action, Attempt, Authority, Delivery, Policy, Route, Scope};
use botd_domain::{CommandId, Hops, TaskId};
use botd_engine::PeerTask;
pub use intake::ResultIntake;
use intake::ReturnPath;
use rustix::fs::{Mode, OFlags, open, openat};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read as _},
    num::NonZeroU64,
    path::Path,
};
use tokio::net::TcpStream;
use uuid::Uuid;

const FILE: &str = "outbox.json";
const LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    command: CommandId,
    to: Binding,
    enrollment: Uuid,
    revision: NonZeroU64,
    generation: Uuid,
    scope: Scope,
    hops: Hops,
    work: Handoff,
    confirmed: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    return_path: Option<ReturnPath>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    version: u8,
    local: Binding,
    entries: Vec<Entry>,
}

impl State {
    fn encode(&self) -> io::Result<Vec<u8>> {
        let bytes = serde_json::to_vec(self)?;
        // Each null can grow into a quoted UUID.
        let reserve = self
            .entries
            .iter()
            .filter(|e| e.confirmed.is_none())
            .count()
            * 34;
        // Two quoted UUIDs and field names replace a null reservation.
        let results = self
            .entries
            .iter()
            .filter_map(|e| e.return_path.as_ref())
            .filter(|path| path.reservation.is_none())
            .count()
            * 128;
        if bytes.len() + reserve + results > LIMIT {
            return Err(invalid("outbox full"));
        }
        Ok(bytes)
    }

    fn validate(&self, local: &Binding) -> io::Result<()> {
        if self.version != 1 || self.local != *local || !local.valid() {
            return Err(invalid("wrong outbox identity or format"));
        }
        let mut seen = HashSet::new();
        let mut reservations = HashSet::new();
        for e in &self.entries {
            if let Some(path) = &e.return_path {
                path.validate(e, &mut reservations)?;
            }
            let route = Route {
                from: local.authority(),
                to: e.to.authority(),
            };
            if !e.to.valid()
                || local.overlaps(&e.to)
                || !seen.insert(e.command)
                || e.command.as_uuid().is_nil()
                || e.enrollment.is_nil()
                || e.generation.is_nil()
                || e.scope.action != Action::HandOff
                || e.scope.validate(&route).is_err()
                || usize::try_from(e.hops.get()) != Ok(e.scope.bots.len())
                || e.confirmed.is_some_and(|id| {
                    id != PeerTask::task_id_for(Delivery {
                        issuer: local.issuer,
                        command: e.command,
                    })
                })
            {
                return Err(invalid("invalid outbox entry"));
            }
            e.work.validate()?;
        }
        self.encode()?;
        Ok(())
    }
}

/// A dedicated directory and a single writer. Reopening clears all live approvals.
pub struct Outbox {
    directory: File,
    state: State,
    healthy: bool,
    active: HashSet<CommandId>,
}

impl Outbox {
    pub fn open(directory: &Path, local: &Authority) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let directory = File::from(open(directory, flags | OFlags::DIRECTORY, Mode::empty())?);
        Self::load(directory, local)
    }

    pub(super) fn open_child(root: &File, local: &Authority) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY;
        Self::load(
            File::from(openat(root, "outbox", flags, Mode::empty())?),
            local,
        )
    }

    fn load(directory: File, local: &Authority) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        private(&directory, true)?;
        directory.try_lock()?;
        let local = Binding::from(local);
        let state: State = match openat(&directory, FILE, flags | OFlags::NONBLOCK, Mode::empty()) {
            Ok(fd) => {
                let file = File::from(fd);
                private(&file, false)?;
                let mut bytes = Vec::new();
                file.take(LIMIT as u64 + 1).read_to_end(&mut bytes)?;
                if bytes.len() > LIMIT {
                    return Err(invalid("oversized outbox"));
                }
                serde_json::from_slice(&bytes).map_err(|_| invalid("invalid outbox"))?
            }
            Err(rustix::io::Errno::NOENT) => State {
                version: 1,
                local: local.clone(),
                entries: Vec::new(),
            },
            Err(e) => return Err(e.into()),
        };
        state.validate(&local)?;
        Ok(Self {
            directory,
            state,
            healthy: true,
            active: HashSet::new(),
        })
    }

    fn entries(&self) -> io::Result<&[Entry]> {
        if !self.healthy {
            return Err(invalid("reopen outbox after uncertain write"));
        }
        Ok(&self.state.entries)
    }

    pub fn pending(&self) -> io::Result<Vec<CommandId>> {
        Ok(self
            .entries()?
            .iter()
            .filter(|e| e.confirmed.is_none())
            .map(|e| e.command)
            .collect())
    }

    pub fn confirmed(&self, command: CommandId) -> io::Result<Option<TaskId>> {
        Ok(self
            .entries()?
            .iter()
            .find(|e| e.command == command)
            .and_then(|e| e.confirmed))
    }

    /// A receipt can identify existing work, never authorize a fresh submission.
    /// Keep the confirmed record immutable even if the write is interrupted.
    pub(super) fn check_restage(
        &self,
        task: TaskId,
        policy: &Policy,
        attempt: &Attempt<'_>,
        work: &Handoff,
    ) -> io::Result<()> {
        let matches = self.entries()?.iter().any(|e| {
            e.command == attempt.command
                && e.confirmed == Some(task)
                && self.state.local == Binding::from(&attempt.route.from)
                && e.to == Binding::from(&attempt.route.to)
                && e.enrollment == attempt.enrollment
                && e.revision <= attempt.revision
                && e.hops == attempt.hops
                && e.scope == *attempt.scope
                && e.work == *work
        });
        if !matches {
            return Err(invalid("no matching confirmed handoff"));
        }
        policy
            .admit(attempt)
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
        Ok(())
    }

    /// For local owner review only.
    pub fn review(&self, command: CommandId) -> io::Result<Option<(Route, &Scope, &Handoff)>> {
        Ok(self
            .entries()?
            .iter()
            .find(|e| e.command == command)
            .map(|e| {
                (
                    Route {
                        from: self.state.local.authority(),
                        to: e.to.authority(),
                    },
                    &e.scope,
                    &e.work,
                )
            }))
    }

    pub fn enqueue(&mut self, policy: &Policy, a: &Attempt<'_>, work: &Handoff) -> io::Result<()> {
        self.approve(policy, a, work, false, None)
    }

    pub fn reauthorize(
        &mut self,
        policy: &Policy,
        a: &Attempt<'_>,
        work: &Handoff,
    ) -> io::Result<()> {
        self.approve(policy, a, work, true, None)
    }

    fn approve(
        &mut self,
        policy: &Policy,
        a: &Attempt<'_>,
        work: &Handoff,
        renew: bool,
        return_path: Option<ReturnPath>,
    ) -> io::Result<()> {
        if !self.healthy
            || Binding::from(&a.route.from) != self.state.local
            || a.scope.action != Action::HandOff
        {
            return Err(invalid("outbox unavailable or wrong sender or action"));
        }
        policy
            .admit(&Attempt {
                now: now()?,
                ..a.clone()
            })
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
        work.validate()?;
        let to = Binding::from(&a.route.to);
        let mut next = self.state.clone();
        match next.entries.iter_mut().find(|e| e.command == a.command) {
            Some(e)
                if renew
                    && e.confirmed.is_none()
                    && e.to == to
                    && e.enrollment == a.enrollment
                    && e.scope == *a.scope
                    && e.work == *work
                    && e.generation != a.generation
                    && e.revision <= a.revision =>
            {
                if e.return_path.is_some() {
                    if e.revision != a.revision {
                        return Err(invalid("result route revision changed"));
                    }
                    intake::check_accept(policy, a)?;
                }
                e.generation = a.generation;
                e.revision = a.revision;
            }
            None if !renew => next.entries.push(Entry {
                command: a.command,
                to,
                enrollment: a.enrollment,
                revision: a.revision,
                generation: a.generation,
                scope: a.scope.clone(),
                hops: a.hops,
                work: work.clone(),
                confirmed: None,
                return_path,
            }),
            _ => return Err(invalid("outbox command conflict")),
        }
        let bytes = next.encode()?;
        self.healthy = false;
        replace_private(&self.directory, FILE, &bytes)?;
        self.state = next;
        self.healthy = true;
        self.active.insert(a.command);
        Ok(())
    }

    pub async fn send(
        &mut self,
        command: CommandId,
        endpoint: &Endpoint,
        socket: TcpStream,
        receiver: &Remote,
        token: &[u8; 32],
        policy: &Policy,
    ) -> io::Result<TaskId> {
        if !self.healthy || !self.active.contains(&command) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut next = self.state.clone();
        let e = next
            .entries
            .iter_mut()
            .find(|e| e.command == command && e.confirmed.is_none())
            .ok_or_else(|| invalid("no pending handoff"))?;
        let route = Route {
            from: next.local.authority(),
            to: e.to.authority(),
        };
        let attempt = Attempt {
            command,
            route: &route,
            scope: &e.scope,
            enrollment: e.enrollment,
            revision: e.revision,
            generation: e.generation,
            hops: e.hops,
            now: now()?,
        };
        if e.return_path.is_some() {
            intake::check_accept(policy, &attempt)?;
        }
        let id = endpoint
            .request_handoff(socket, receiver, token, policy, &attempt, &e.work)
            .await?;
        e.confirmed = Some(id);
        let directory = self.directory.try_clone()?;
        // Cancellation during replacement leaves the on-disk outcome unknown.
        self.healthy = false;
        self.state = tokio::task::spawn_blocking(move || -> io::Result<State> {
            replace_private(&directory, FILE, &next.encode()?)?;
            Ok(next)
        })
        .await
        .map_err(io::Error::other)??;
        self.active.remove(&command);
        self.healthy = true;
        Ok(id)
    }
}
