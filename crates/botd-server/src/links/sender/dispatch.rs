//! Local operator review of one child handoff on a live sender daemon.
use super::{Binding, Sender, invalid, private, read, strict};
use botd_config::{Config, XdgPaths};
use botd_domain::{CommandId, Origin, TaskId, federation::Scope};
use botd_engine::Engine;
use botd_protocol::{RequestBody, ResponseBody};
use rustix::fs::{Mode, OFlags, open};
use sha2::{Digest as _, Sha256};
use std::fs::File;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(crate) struct Dispatcher {
    path: PathBuf,
    root: File,
    local: Binding,
    config: Config,
}

pub(crate) struct Challenge {
    review: CommandId,
    parent: TaskId,
    command: CommandId,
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
        let (parent, command, approval) = match body {
            RequestBody::ReviewPeerSend { parent, command } => (parent, command, None),
            RequestBody::SendPeerTask {
                parent,
                command,
                review,
            } => {
                let old = prior?;
                if old.parent != parent
                    || old.command != command
                    || old.review != review
                    || Instant::now() >= old.until
                {
                    return None;
                }
                (parent, command, Some(old))
            }
            _ => return None,
        };
        if parent.as_uuid().is_nil() || command.as_uuid().is_nil() {
            return None;
        }
        let path = self.path.clone();
        let config = self.config.clone();
        let local_paths = paths.clone();
        let sender = tokio::task::spawn_blocking(move || {
            Sender::open_for(&path, command, &local_paths, &config, Some(parent))
        })
        .await
        .ok()?
        .ok()?;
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
        if let Some(task) = sender.confirmed().ok()? {
            // A different operator may have completed this command while our
            // prompt was open. Its receipt cannot validate an older challenge.
            return approval.is_none().then(|| Ok(receipt(task)));
        }
        let hash = digest(&sender).ok()?;
        let Some(approval) = approval else {
            let review = CommandId::from_uuid(Uuid::now_v7());
            *slot = Some(Challenge {
                review,
                parent,
                command,
                digest: hash,
                until: Instant::now() + Duration::from_secs(60),
            });
            let summary = format!("Parent: {parent}\n{}", sender.review());
            return Some(Ok(ResponseBody::PeerSendReview {
                parent,
                command,
                review,
                summary,
            }));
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
        let scope = scope.clone();
        let Ok(task) = sender.deliver(paths, &self.config, Some(guard)).await else {
            return Some(Err(()));
        };
        if engine.check_peer_parent(by, parent, &scope).await.is_err() {
            return Some(Err(()));
        }
        Some(Ok(receipt(task)))
    }
}
