//! Local operator review of one child handoff on a live sender daemon.
use super::{Binding, Sender, invalid, private, read, strict};
use botd_config::{Config, XdgPaths};
use botd_domain::{CommandId, Origin, TaskId, federation::Scope};
use botd_engine::Engine;
use botd_protocol::{PeerWorkerAction, ReleasedText, RequestBody, ResponseBody};
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest as _, Sha256};
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OwnedMutexGuard};
use uuid::Uuid;

pub(crate) struct Dispatcher {
    writer: Arc<Mutex<()>>,
    path: PathBuf,
    root: File,
    local: Binding,
    config: Config,
}

pub(crate) struct Challenge {
    review: CommandId,
    parent: TaskId,
    command: CommandId,
    operation: Operation,
    digest: [u8; 32],
    until: Instant,
}

/// This value is never constructed by the unauthenticated frame decoder.
pub(crate) struct Guard {
    engine: Engine,
    by: Origin,
    root: File,
    profile: Vec<u8>,
    local: Binding,
    paths: XdgPaths,
    config: Config,
    route: botd_domain::federation::Route,
    parent: TaskId,
    until: Instant,
}

impl Guard {
    pub(crate) async fn verify(&self, scope: &Scope, parent: Option<TaskId>) -> io::Result<()> {
        self.engine
            .check_peer_parent(&self.by, self.parent, scope)
            .await
            .map_err(|_| invalid("parent unavailable"))?;
        super::check_sender(&self.paths, &self.config, &self.route, scope)?;
        private(&self.root, true)?;
        if self.root.metadata()?.mode() & 0o7777 != 0o700
            || strict::<Binding>(&self.root, "identity.json")? != self.local
        {
            return Err(invalid("sender identity unavailable"));
        }
        if parent != Some(self.parent)
            || read(&self.root, "sender.json")? != self.profile
            || Instant::now() >= self.until
        {
            return Err(invalid("expired or changed peer handoff"));
        }
        Ok(())
    }
}

fn digest(sender: &Sender) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(Sha256::digest(&sender.snapshot));
    hash.update([u8::from(sender.retry)]);
    hash.update(serde_json::to_vec(&sender.work)?);
    Ok(hash.finalize().into())
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Operation {
    Send,
    Restage(TaskId),
    Worker(TaskId, PeerWorkerAction),
}

impl Operation {
    fn prompt(
        self,
        sender: &Sender,
        parent: TaskId,
        command: CommandId,
        review: CommandId,
    ) -> Option<ResponseBody> {
        let summary = match self {
            Self::Worker(task, action) => {
                let summary = sender.worker_review(parent, task, action).ok()?;
                return Some(ResponseBody::PeerWorkerReview {
                    parent,
                    command,
                    task,
                    action,
                    review,
                    summary: ReleasedText(summary),
                });
            }
            Self::Restage(task) => format!(
                "Parent: {parent}\nConfirmed task: {task}\n{}",
                sender.review()
            ),
            Self::Send => format!("Parent: {parent}\n{}", sender.review()),
        };
        Some(ResponseBody::PeerSendReview {
            parent,
            command,
            review,
            summary,
        })
    }
}

struct Dispatch {
    parent: TaskId,
    command: CommandId,
    operation: Operation,
    approval: Option<Challenge>,
}

impl Dispatch {
    fn parse(body: &RequestBody, prior: Option<Challenge>) -> Option<Self> {
        let (parent, command, operation, answer) = match *body {
            RequestBody::ReviewPeerSend { parent, command } => {
                (parent, command, Operation::Send, None)
            }
            RequestBody::SendPeerTask {
                parent,
                command,
                review,
            } => (parent, command, Operation::Send, Some(review)),
            RequestBody::ReviewPeerWorker {
                parent,
                command,
                task,
                action,
            } => (parent, command, Operation::Worker(task, action), None),
            RequestBody::ConfirmPeerWorker {
                parent,
                command,
                task,
                action,
                review,
            } => (
                parent,
                command,
                Operation::Worker(task, action),
                Some(review),
            ),
            RequestBody::ReviewPeerRestage {
                parent,
                command,
                task,
            } => (parent, command, Operation::Restage(task), None),
            RequestBody::RestagePeerTask {
                parent,
                command,
                task,
                review,
            } => (parent, command, Operation::Restage(task), Some(review)),
            _ => return None,
        };
        let approval = if let Some(review) = answer {
            let old = prior?;
            if old.parent != parent
                || old.command != command
                || old.operation != operation
                || old.review != review
                || Instant::now() >= old.until
            {
                return None;
            }
            Some(old)
        } else {
            None
        };
        if parent.as_uuid().is_nil() || command.as_uuid().is_nil() {
            return None;
        }
        Some(Self {
            parent,
            command,
            operation,
            approval,
        })
    }
}

impl Dispatcher {
    pub(crate) fn open(path: &Path, config: &Config) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let root = File::from(open(path, flags, Mode::empty())?);
        private(&root, true)?;
        let local: Binding = strict(&root, "identity.json")?;
        if root.metadata()?.mode() & 0o7777 != 0o700
            || !local.valid()
            || &local.name != crate::info::identity(config).daemon()
        {
            return Err(invalid("wrong sender authority"));
        }
        super::key_pair(&root, &local, "sender.der", "sender.pk8")?;
        Ok(Self {
            writer: Arc::default(),
            path: path.to_owned(),
            root,
            local,
            config: config.clone(),
        })
    }

    fn matches(&self, sender: &Sender) -> io::Result<bool> {
        let pinned = self.root.metadata()?;
        let current = sender.root.metadata()?;
        Ok(
            (pinned.dev(), pinned.ino()) == (current.dev(), current.ino())
                && Binding::from(&sender.policy.route.from) == self.local,
        )
    }

    async fn open_sender(
        &self,
        paths: &XdgPaths,
        parent: TaskId,
        command: CommandId,
    ) -> Option<(Sender, OwnedMutexGuard<()>)> {
        // Serialize only this daemon's access to its single-writer outbox.
        // Reopen after waiting so each request sees the latest receipt and policy.
        let turn = tokio::time::timeout(Duration::from_secs(10), self.writer.clone().lock_owned())
            .await
            .ok()?;
        let path = self.path.clone();
        let config = self.config.clone();
        let local_paths = paths.clone();
        tokio::task::spawn_blocking(move || {
            Sender::open_for(&path, command, &local_paths, &config, Some(parent))
                .map(|sender| (sender, turn))
        })
        .await
        .ok()?
        .ok()
    }

    pub(crate) async fn answer(
        &self,
        engine: &Engine,
        paths: &XdgPaths,
        by: &Origin,
        body: RequestBody,
        slot: &mut Option<Challenge>,
    ) -> Option<Result<ResponseBody, ()>> {
        let prior = slot.take();
        if by != &engine.identity().local_origin() {
            return None;
        }
        let Dispatch {
            parent,
            command,
            operation,
            approval,
        } = Dispatch::parse(&body, prior)?;
        let opened = self.open_sender(paths, parent, command).await?;
        // Release the file locks before waking the next waiter, even on refusal.
        let _turn = opened.1;
        let sender = opened.0;
        if !self.matches(&sender).ok()? {
            return None;
        }
        let scope = &sender.policy.link[0].scope;
        engine.check_peer_parent(by, parent, scope).await.ok()?;
        let receipt = |task| ResponseBody::PeerSent {
            parent,
            command,
            task,
        };
        match operation {
            Operation::Restage(task) => sender.check_restage(task).ok()?,
            Operation::Worker(task, _) => sender.check_worker(task).ok()?,
            Operation::Send => {
                if let Some(task) = sender.confirmed().ok()? {
                    // A receipt cannot validate an earlier challenge.
                    return approval.is_none().then(|| Ok(receipt(task)));
                }
            }
        }
        let hash = digest(&sender).ok()?;
        let Some(approval) = approval else {
            let review = CommandId::from_uuid(Uuid::now_v7());
            let prompt = operation.prompt(&sender, parent, command, review)?;
            *slot = Some(Challenge {
                review,
                parent,
                command,
                operation,
                digest: hash,
                until: Instant::now() + Duration::from_secs(60),
            });
            return Some(Ok(prompt));
        };
        if approval.digest != hash || Instant::now() >= approval.until {
            return None;
        }
        let guard = Box::new(Guard {
            engine: engine.clone(),
            by: by.clone(),
            root: sender.root.try_clone().ok()?,
            profile: sender.snapshot.clone(),
            local: self.local.clone(),
            paths: paths.clone(),
            config: self.config.clone(),
            route: sender.policy.route.clone(),
            parent,
            until: approval.until,
        });
        let restage = match operation {
            Operation::Worker(task, action) => {
                return Some(
                    sender
                        .exchange(engine, by, parent, task, action, guard)
                        .await,
                );
            }
            Operation::Restage(task) => Some(task),
            Operation::Send => None,
        };
        let scope = scope.clone();
        let Ok(task) = sender
            .deliver(paths, &self.config, Some(guard), restage)
            .await
        else {
            return Some(Err(()));
        };
        if engine.check_peer_parent(by, parent, &scope).await.is_err() {
            return Some(Err(()));
        }
        Some(Ok(if restage.is_some() {
            ResponseBody::PeerRestageAttempted {
                parent,
                command,
                task,
            }
        } else {
            receipt(task)
        }))
    }
}
