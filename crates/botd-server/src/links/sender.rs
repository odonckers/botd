//! One explicit local owner handoff. No agent API or automatic retries.
pub(crate) mod dispatch;
mod worker;
use super::outbox::Outbox;
use super::profile::{key_pair, read, strict};
use super::transport::{Endpoint, Handoff, Remote, now};
use super::{Binding, Version, invalid, private};
use botd_config::{Config, XdgPaths, bots, value::ContactMode};
use botd_domain::federation::{Action, Actor, Attempt, Grant, Policy, Route, Scope, Subject};
use botd_domain::{CommandId, Hops, TaskId};
use rustix::fs::{Mode, OFlags, open};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs::File;
use std::io;
use std::net::SocketAddr;
use std::num::NonZeroU64;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::Duration;
use tokio::net::TcpStream;
use uuid::Uuid;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    version: u8,
    local: Binding,
    receiver: Binding,
    connect: SocketAddr,
    enrollment: Uuid,
    revision: NonZeroU64,
    eligible: Vec<Actor>,
    link: Grant,
    bot: Grant,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<ResultSettings>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ResultSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    connect: Option<SocketAddr>,
    enrollment: Uuid,
    revision: NonZeroU64,
    link: Grant,
    bot: Grant,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Work {
    title: String,
    brief: String,
}

fn check_sender(paths: &XdgPaths, config: &Config, route: &Route, scope: &Scope) -> io::Result<()> {
    let local = crate::info::identity(config);
    let [actor] = scope.bots.as_slice() else {
        return Err(invalid("expected one local sender"));
    };
    let Subject::Bot(bot) = actor.principal.subject else {
        return Err(invalid("invalid local bot"));
    };
    let directory = bots::load(paths).map_err(|_| invalid("cannot load local bot directory"))?;
    let mut matches = directory
        .bots
        .iter()
        .filter(|entry| entry.id == bot.as_uuid() || entry.name.as_str() == actor.address.name());
    let entry = matches.next().ok_or_else(|| invalid("unknown local bot"))?;
    if !directory.problems.is_empty()
        || matches.next().is_some()
        || entry.file.id.is_none()
        || entry.id != bot.as_uuid()
        || entry.name.as_str() != actor.address.name()
        || entry.file.contact == ContactMode::Internal
        || local.daemon() != &route.from.name
        || local.owner() != &scope.person.address
        || scope.action != Action::HandOff
    {
        return Err(invalid("manual sender identity unavailable"));
    }
    Ok(())
}

impl Settings {
    fn worker_address(&self) -> io::Result<Option<SocketAddr>> {
        let worker_addr = self.result.as_ref().and_then(|result| result.connect);
        if worker_addr.is_some_and(|addr| {
            !addr.ip().is_loopback() || addr.port() == 0 || addr == self.connect
        }) {
            return Err(invalid("invalid dedicated worker endpoint"));
        }
        Ok(worker_addr)
    }
}

/// Holds both owner locks while the exact request is reviewed.
pub struct Sender {
    root: File,
    snapshot: Vec<u8>,
    addr: SocketAddr,
    worker_addr: Option<SocketAddr>,
    policy: Policy,
    outbox: Outbox,
    command: CommandId,
    work: Handoff,
    retry: bool,
    result: Option<Version>,
}

impl Sender {
    pub fn open(
        directory: &Path,
        command: CommandId,
        paths: &XdgPaths,
        config: &Config,
    ) -> io::Result<Self> {
        Self::open_for(directory, command, paths, config, None)
    }

    fn open_for(
        directory: &Path,
        command: CommandId,
        paths: &XdgPaths,
        config: &Config,
        parent: Option<TaskId>,
    ) -> io::Result<Self> {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW;
        let root = File::from(open(directory, flags, Mode::empty())?);
        private(&root, true)?;
        if root.metadata()?.mode() & 0o7777 != 0o700 {
            return Err(invalid("sender directory requires mode 0700"));
        }
        root.try_lock()?;
        let snapshot = read(&root, "sender.json")?;
        let settings: Settings = super::profile::decode(&snapshot)?;
        if !matches!(
            (settings.version, &settings.result),
            (1, None) | (2, Some(_))
        ) || settings.connect.port() == 0
            || !settings.connect.ip().is_loopback()
            || settings.local != strict::<Binding>(&root, "identity.json")?
            || !settings.local.valid()
            || !settings.receiver.valid()
            || settings.local.overlaps(&settings.receiver)
        {
            return Err(invalid("invalid sender profile or binding"));
        }
        let worker_addr = settings.worker_address()?;
        let mut policy = Policy {
            route: Route {
                from: settings.local.authority(),
                to: settings.receiver.authority(),
            },
            enrollment: settings.enrollment,
            revision: settings.revision,
            generation: Uuid::now_v7(),
            max_hops: Hops::new(config.bots.max_hops.get()),
            eligible: settings.eligible,
            link: vec![settings.link],
            bot: vec![settings.bot],
        };
        let result = if let Some(result) = settings.result {
            let mut scope = policy.link[0].scope.clone();
            scope.action = Action::AcceptResult;
            if parent.is_none()
                || result.enrollment.is_nil()
                || result.link.scope != scope
                || result.bot.scope != scope
            {
                return Err(invalid("invalid parent or result grants"));
            }
            // Transport checks HandOff again after TLS. A result-bound
            // dispatch must also stop if either return permission expired.
            policy.link[0].expires = policy.link[0].expires.min(result.link.expires);
            policy.bot[0].expires = policy.bot[0].expires.min(result.bot.expires);
            policy.link.push(result.link);
            policy.bot.push(result.bot);
            Some(Version {
                enrollment: result.enrollment,
                revision: result.revision,
            })
        } else {
            None
        };
        let scope = &policy.link[0].scope;
        check_sender(paths, config, &policy.route, scope)?;
        let outbox = Outbox::open_child(&root, &policy.route.from)?;
        let (work, retry) = if let Some((route, original, work)) = outbox.review(command)? {
            if route != policy.route || original != scope || work.parent != parent {
                return Err(invalid("outbox route or origin changed"));
            }
            (work.clone(), true)
        } else {
            let Work { title, brief } = strict(&root, "work.json")?;
            (
                Handoff {
                    parent,
                    title,
                    brief,
                },
                false,
            )
        };
        work.validate()?;
        let sender = Self {
            root,
            snapshot,
            addr: settings.connect,
            worker_addr,
            policy,
            outbox,
            command,
            work,
            retry,
            result,
        };
        if sender.confirmed()?.is_none() {
            let attempt = Self::attempt(&sender.policy, sender.command)?;
            sender
                .outbox
                .check_dispatch(&sender.policy, &attempt, sender.result)?;
            sender
                .policy
                .admit(&attempt)
                .map_err(|_| invalid("sender policy refuses handoff"))?;
        }
        Ok(sender)
    }

    fn attempt(policy: &Policy, command: CommandId) -> io::Result<Attempt<'_>> {
        Ok(Attempt {
            route: &policy.route,
            scope: &policy.link[0].scope,
            command,
            enrollment: policy.enrollment,
            revision: policy.revision,
            generation: policy.generation,
            now: now()?,
            hops: Hops::new(1),
        })
    }

    pub fn confirmed(&self) -> io::Result<Option<TaskId>> {
        self.outbox.confirmed(self.command)
    }

    pub fn review(&self) -> String {
        let confirmed = self.confirmed();
        let kind = if let Ok(Some(_)) = confirmed {
            "Request local review of the original confirmed handoff"
        } else if self.retry {
            "Reauthorize original pending handoff"
        } else {
            "New handoff"
        };
        self.describe(kind, matches!(confirmed, Ok(None)))
    }

    fn describe(&self, kind: &str, pin: bool) -> String {
        let policy = &self.policy;
        let scope = &policy.link[0].scope;
        let mut text = format!(
            "{kind}\nCommand: {}\nEndpoint: {}\nEnrollment: {} revision {}\n",
            self.command, self.addr, policy.enrollment, policy.revision
        );
        if let Some(result) = self.result.filter(|_| pin) {
            let _ = writeln!(
                text,
                "AcceptResult: receiver enrollment {} revision {} (pin only, no result requested)",
                result.enrollment, result.revision
            );
        }
        for (label, authority) in [
            ("Sender", &policy.route.from),
            ("Receiver", &policy.route.to),
        ] {
            let _ = write!(
                text,
                "{label}: {} ({})\n  SPKI SHA-256: ",
                authority.name, authority.issuer
            );
            for byte in authority.key_fingerprint {
                let _ = write!(text, "{byte:02x}");
            }
            text.push('\n');
        }
        for (label, actor) in [
            ("Owner", &scope.person),
            ("Via", &scope.bots[0]),
            ("To", &scope.recipient),
        ] {
            let _ = writeln!(
                text,
                "{label}: {} ({:?})",
                actor.address, actor.principal.subject
            );
        }
        let _ = writeln!(
            text,
            "Title: {:?}\nBrief: {:?}",
            self.work.title, self.work.brief
        );
        text
    }

    fn check_restage(&self, task: TaskId) -> io::Result<()> {
        self.outbox.check_restage(
            task,
            &self.policy,
            &Self::attempt(&self.policy, self.command)?,
            &self.work,
        )
    }

    fn recheck(&self, paths: &XdgPaths, config: &Config) -> io::Result<()> {
        if read(&self.root, "sender.json")? != self.snapshot
            || strict::<Binding>(&self.root, "identity.json")?
                != Binding::from(&self.policy.route.from)
            || config.bots.max_hops.get() == 0
        {
            return Err(invalid("sender settings changed during review"));
        }
        check_sender(
            paths,
            config,
            &self.policy.route,
            &self.policy.link[0].scope,
        )
    }

    /// Call only after explicit approval of this snapshot on the local terminal.
    pub async fn send(self, paths: &XdgPaths, config: &Config) -> io::Result<TaskId> {
        self.deliver(paths, config, None, None).await
    }

    fn endpoints(
        &self,
        guard: Option<Box<dispatch::Guard>>,
    ) -> io::Result<(Endpoint, Remote, [u8; 32])> {
        let local = Binding::from(&self.policy.route.from);
        let mut endpoint: Endpoint = key_pair(&self.root, &local, "sender.der", "sender.pk8")?;
        endpoint.guard = guard;
        let receiver = Remote::new(
            self.policy.route.to.clone(),
            read(&self.root, "receiver.der")?.into(),
        )?;
        let token = read(&self.root, "transfer.token")?
            .try_into()
            .map_err(|_| invalid("invalid transfer credential"))?;
        Ok((endpoint, receiver, token))
    }

    async fn deliver(
        mut self,
        paths: &XdgPaths,
        config: &Config,
        guard: Option<Box<dispatch::Guard>>,
        restage: Option<TaskId>,
    ) -> io::Result<TaskId> {
        if let Some(task) = restage {
            if guard.is_none() {
                return Err(invalid("review requires a local parent"));
            }
            self.check_restage(task)?;
        } else if let Some(task) = self.confirmed()? {
            return Ok(task);
        }
        self.recheck(paths, config)?;
        let (endpoint, receiver, token) = self.endpoints(guard)?;
        let policy = &self.policy;
        let attempt = Self::attempt(policy, self.command)?;
        if restage.is_none() {
            if self.retry {
                self.outbox.reauthorize(policy, &attempt, &self.work)?;
            } else if let Some(receiver) = self.result {
                self.outbox
                    .enqueue_for_result(policy, &attempt, &self.work, receiver)?;
            } else {
                self.outbox.enqueue(policy, &attempt, &self.work)?;
            }
        }
        let socket = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(self.addr))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)??;
        self.recheck(paths, config)?;
        if let Some(task) = restage {
            self.check_restage(task)?;
            endpoint
                .request_review(socket, &receiver, &token, policy, &attempt, &self.work)
                .await?;
            return Ok(task);
        }
        self.outbox
            .send(self.command, &endpoint, socket, &receiver, &token, policy)
            .await
    }
}
