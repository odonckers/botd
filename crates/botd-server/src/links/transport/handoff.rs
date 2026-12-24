//! Single-request TLS exchange. A successful write does not prove acceptance.
use super::super::{Registry, Session, Version};
use super::{DEADLINE, Endpoint, Remote, inspect, refused};
use botd_domain::federation::{Action, Actor, Attempt, Delivery, Denial, Policy, Scope, Subject};
use botd_domain::{
    Address, CommandId, Hops, MAX_CHAIN, TEXT_LIMIT, TITLE_LIMIT, TaskId, Timestamp,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
mod reply;
mod worker;
pub use reply::{Incoming, PreparedReply};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use uuid::Uuid;

const LIMIT: usize = 128 * 1024;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    pub parent: Option<TaskId>,
    pub title: String,
    pub brief: String,
}
fn malformed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid peer handoff")
}
fn valid(text: &str, limit: usize) -> bool {
    text.len() <= limit * 4
        && !text.trim().is_empty()
        && !text.contains('\0')
        && text.chars().count() <= limit
}
impl Handoff {
    pub(in crate::links) fn validate(&self) -> io::Result<()> {
        if self.parent.is_some_and(|id| id.as_uuid().is_nil())
            || !valid(&self.title, TITLE_LIMIT)
            || !valid(&self.brief, TEXT_LIMIT)
        {
            return Err(malformed());
        }
        Ok(())
    }
}

// Claims are matched against local records, never treated as authenticated actors.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    id: Uuid,
    address: Address,
}
impl Claim {
    fn id(actor: &Actor) -> Uuid {
        match actor.principal.subject {
            Subject::Person(id) => id,
            Subject::Bot(id) => id.as_uuid(),
        }
    }
    fn of(actor: &Actor) -> Self {
        Self {
            id: Self::id(actor),
            address: actor.address.clone(),
        }
    }
    fn matches(&self, actor: &Actor) -> bool {
        self.id == Self::id(actor) && self.address == actor.address
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Handoff,
    Review,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    version: u8,
    kind: Kind,
    command: CommandId,
    person: Claim,
    bots: Vec<Claim>,
    recipient: Claim,
    hops: Hops,
    work: Handoff,
}
impl Frame {
    fn encode(
        kind: Kind,
        command: CommandId,
        scope: &Scope,
        hops: Hops,
        work: &Handoff,
    ) -> io::Result<(u32, Vec<u8>)> {
        work.validate()?;
        let frame = Frame {
            version: 1,
            kind,
            command,
            person: Claim::of(&scope.person),
            bots: scope.bots.iter().map(Claim::of).collect(),
            recipient: Claim::of(&scope.recipient),
            hops,
            work: work.clone(),
        };
        let bytes = serde_json::to_vec(&frame).map_err(|_| malformed())?;
        if bytes.len() > LIMIT {
            return Err(malformed());
        }
        let size = u32::try_from(bytes.len()).map_err(|_| malformed())?;
        Ok((size, bytes))
    }

    fn matches(&self, scope: &Scope) -> bool {
        scope.action == Action::HandOff
            && self.person.matches(&scope.person)
            && self.recipient.matches(&scope.recipient)
            && self.bots.len() == scope.bots.len()
            && self
                .bots
                .iter()
                .zip(&scope.bots)
                .all(|(claim, actor)| claim.matches(actor))
    }
    async fn read(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<(Self, [u8; 32])> {
        let size = reader.read_u32().await? as usize;
        if !(1..=LIMIT).contains(&size) {
            return Err(malformed());
        }
        let mut body = vec![0; size];
        reader.read_exact(&mut body).await?;
        let frame: Self = serde_json::from_slice(&body).map_err(|_| malformed())?;
        if frame.version != 1
            || frame.command.as_uuid().is_nil()
            || frame.bots.is_empty()
            || frame.bots.len() > MAX_CHAIN - 2
            || frame.hops.get() as usize != frame.bots.len()
            || frame.person.id.is_nil()
            || frame.recipient.id.is_nil()
            || frame.bots.iter().any(|bot| bot.id.is_nil())
        {
            return Err(malformed());
        }
        // Serde also accepts positional arrays for structs. The wire format
        // requires named objects. Parse typed fields first to reject duplicates.
        let shape: serde_json::Value = serde_json::from_slice(&body).map_err(|_| malformed())?;
        if !shape["kind"].is_string()
            || !shape["work"].is_object()
            || !shape["person"].is_object()
            || !shape["recipient"].is_object()
            || !shape["bots"]
                .as_array()
                .is_some_and(|bots| bots.iter().all(serde_json::Value::is_object))
        {
            return Err(malformed());
        }
        frame.work.validate()?;
        Ok((frame, Sha256::digest(&body).into()))
    }
}

/// Admit under the same guards as the subsequent acceptance decision.
/// Never queue a pending frame across a policy reload.
pub struct Pending {
    // Set only by the trusted local service, never by a wire field.
    worker: Option<WorkerMode>,
    frame: Frame,
    session: Session,
    version: Version,
    generation: Uuid,
}
#[derive(Clone)]
struct Receiver {
    listener: Option<std::sync::Weak<()>>,
    frame: Arc<Pending>,
    links: Arc<Mutex<Registry>>,
    policy: Arc<Mutex<Policy>>,
}

impl botd_engine::PeerAuthority for Receiver {
    type Guard<'a> = (MutexGuard<'a, Registry>, MutexGuard<'a, Policy>);

    fn acquire(&self) -> Result<Self::Guard<'_>, Denial> {
        Ok((
            self.links.try_lock().map_err(|_| Denial::ChangedPolicy)?,
            self.policy.try_lock().map_err(|_| Denial::ChangedPolicy)?,
        ))
    }

    fn resolve(&self, guard: &Self::Guard<'_>) -> Result<botd_engine::PeerTask, Denial> {
        if self
            .listener
            .as_ref()
            .is_some_and(|live| live.upgrade().is_none())
        {
            return Err(Denial::ChangedPolicy);
        }
        let (delivery, scope, work) = self.frame.admit(&guard.0, &guard.1)?;
        Ok(botd_engine::PeerTask {
            binding: Some(botd_engine::PeerBinding {
                sender_key: guard.1.route.from.key_fingerprint,
                receiver_key: guard.1.route.to.key_fingerprint,
                enrollment: self.frame.version.enrollment,
                revision: self.frame.version.revision,
            }),
            delivery,
            scope: scope.clone(),
            parent: work.parent,
            title: work.title.clone(),
            brief: work.brief.clone(),
        })
    }
}

/// Receiver-local view for an authenticated owner. No authority to execute.
pub struct Review(botd_engine::PeerReview<Receiver>);

impl Review {
    pub(in crate::links) fn with_current<T>(
        &self,
        operation: impl FnOnce() -> T,
    ) -> Result<T, botd_engine::PeerError> {
        self.0.with_current(operation)
    }

    pub(in crate::links) async fn refresh(
        &self,
        engine: &botd_engine::Engine,
        by: &botd_domain::Origin,
    ) -> Result<(), botd_engine::PeerError> {
        engine.refresh_peer_review(&self.0, by).await
    }

    pub fn request(&self) -> Result<&botd_engine::PeerTask, botd_engine::PeerError> {
        self.0
            .request()
            .inspect_err(|reason| tracing::warn!(?reason, "peer task review expired"))
    }
}

/// A queue review that also checks the separate worker grant on every use.
pub struct WorkerReview(Review, Option<Arc<Mutex<Registry>>>);

/// Chosen by the trusted local service before presenting the start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerMode {
    Local,
    WithReturn,
}

impl WorkerReview {
    pub(in crate::links) fn into_parts(self) -> (Review, Option<Arc<Mutex<Registry>>>) {
        (self.0, self.1)
    }
}

impl Pending {
    /// Require both grants on a fresh frame. This cannot create a task or
    /// replace the owner's two decisions.
    pub async fn worker_review(
        self,
        engine: &botd_engine::Engine,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<WorkerReview, botd_engine::PeerError> {
        self.worker(engine, links, policy, WorkerMode::Local, None)
            .await
    }

    /// Opt in before starting. An ordinary worker cannot be upgraded later.
    pub async fn returning_worker_review(
        self,
        engine: &botd_engine::Engine,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<WorkerReview, botd_engine::PeerError> {
        self.worker(engine, links, policy, WorkerMode::WithReturn, None)
            .await
    }

    pub(super) async fn worker(
        mut self,
        engine: &botd_engine::Engine,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
        mode: WorkerMode,
        listener: Option<std::sync::Weak<()>>,
    ) -> Result<WorkerReview, botd_engine::PeerError> {
        if !matches!(self.frame.kind, Kind::Handoff) || self.frame.work.parent.is_none() {
            return Err(botd_engine::PeerError::Conflict);
        }
        let returns = matches!(mode, WorkerMode::WithReturn).then(|| links.clone());
        self.worker = Some(mode);
        self.review_on(engine, links, policy, listener)
            .await
            .map(|review| WorkerReview(review, returns))
    }

    /// Compare a new authenticated frame to durable work without submitting it.
    pub async fn review(
        self,
        engine: &botd_engine::Engine,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<Review, botd_engine::PeerError> {
        self.review_on(engine, links, policy, None).await
    }

    async fn review_on(
        self,
        engine: &botd_engine::Engine,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
        listener: Option<std::sync::Weak<()>>,
    ) -> Result<Review, botd_engine::PeerError> {
        let command = self.frame.command;
        engine
            .review_peer(Receiver {
                listener,
                frame: Arc::new(self),
                links,
                policy,
            })
            .await
            .map(Review)
            .inspect(|_| tracing::info!(%command,"peer task matched for owner review"))
            .inspect_err(|reason| tracing::warn!(%command,?reason,"peer task review denied"))
    }

    /// Consumes this authenticated frame. A local acceptance is not permission
    /// to execute the work or disclose the result over the link.
    pub async fn commit(
        self,
        engine: &botd_engine::Engine,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> Result<botd_engine::PeerAccepted, botd_engine::PeerError> {
        if matches!(self.frame.kind, Kind::Review) {
            return Err(botd_engine::PeerError::Conflict);
        }
        let result = engine
            .accept_peer(Receiver {
                listener: None,
                frame: Arc::new(self),
                links,
                policy,
            })
            .await;
        match &result {
            Ok(accepted) => {
                tracing::info!(task = %accepted.task, duplicate = accepted.duplicate, "peer handoff accepted");
            }
            Err(reason) => tracing::warn!(?reason, "peer handoff not accepted"),
        }
        result
    }
}

impl Pending {
    pub fn admit<'a>(
        &'a self,
        registry: &'a Registry,
        policy: &'a Policy,
    ) -> Result<(Delivery, &'a Scope, &'a Handoff), Denial> {
        if !registry.current(&self.session) {
            return Err(Denial::UnboundRoute);
        }
        if self.generation != policy.generation
            || registry.version(&self.session.peer) != Some(self.version)
        {
            return Err(Denial::ChangedPolicy);
        }
        let scope = policy
            .link
            .iter()
            .map(|grant| &grant.scope)
            .find(|scope| self.frame.matches(scope))
            .ok_or(Denial::LinkAccess)?;
        let attempt = Attempt {
            route: &policy.route,
            scope,
            command: self.frame.command,
            enrollment: self.version.enrollment,
            revision: self.version.revision,
            generation: policy.generation,
            now: now().map_err(|_| Denial::ClockUnavailable)?,
            hops: self.frame.hops,
        };
        let delivery = registry.receive(&self.session, policy, &attempt)?;
        let actions: &[Action] = match self.worker {
            None => &[],
            Some(WorkerMode::Local) => &[Action::StartWorker],
            Some(WorkerMode::WithReturn) => &[Action::StartWorker, Action::ReturnResult],
        };
        for &action in actions {
            let worker = Scope {
                action,
                ..scope.clone()
            };
            registry.receive(
                &self.session,
                policy,
                &Attempt {
                    scope: &worker,
                    ..attempt
                },
            )?;
        }
        Ok((delivery, scope, &self.frame.work))
    }
}
pub(in crate::links) fn now() -> io::Result<Timestamp> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    Ok(Timestamp(
        i64::try_from(elapsed.as_millis()).map_err(io::Error::other)?,
    ))
}
impl Endpoint {
    /// Supply trusted local work and hold the current sending policy stable.
    /// Reconcile the original command on any uncertain write.
    pub async fn send_handoff(
        &self,
        socket: TcpStream,
        receiver: &Remote,
        token: &[u8; 32],
        policy: &Policy,
        attempt: &Attempt<'_>,
        work: &Handoff,
    ) -> io::Result<()> {
        let (mut stream, _) = self
            .write_handoff(
                socket,
                receiver,
                token,
                policy,
                attempt,
                (Kind::Handoff, work),
            )
            .await?;
        timeout(DEADLINE, stream.shutdown())
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
    }

    /// A new authenticated comparison against a prior receipt. The receiver
    /// never sends a decision, receipt or even a staging result on this path.
    pub(in crate::links) async fn request_review(
        &self,
        socket: TcpStream,
        receiver: &Remote,
        token: &[u8; 32],
        policy: &Policy,
        attempt: &Attempt<'_>,
        work: &Handoff,
    ) -> io::Result<()> {
        let (mut stream, _) = self
            .write_handoff(
                socket,
                receiver,
                token,
                policy,
                attempt,
                (Kind::Review, work),
            )
            .await?;
        timeout(DEADLINE, stream.shutdown())
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
    }

    async fn write_handoff(
        &self,
        socket: TcpStream,
        receiver: &Remote,
        token: &[u8; 32],
        policy: &Policy,
        attempt: &Attempt<'_>,
        (kind, work): (Kind, &Handoff),
    ) -> io::Result<(tokio_rustls::client::TlsStream<TcpStream>, [u8; 32])> {
        if attempt.route.from != self.local.authority
            || attempt.route.to != receiver.authority
            || attempt.scope.action != Action::HandOff
        {
            tracing::warn!(command = %attempt.command, "outbound handoff route or action mismatch");
            return Err(refused());
        }
        let authorize = || -> io::Result<()> {
            policy
                .admit(&Attempt {
                    now: now()?,
                    ..attempt.clone()
                })
                .map_err(|reason| {
                    tracing::warn!(command = %attempt.command, ?reason, "outbound peer handoff denied");
                    refused()
                })?;
            Ok(())
        };
        authorize()?;
        let (size, bytes) =
            Frame::encode(kind, attempt.command, attempt.scope, attempt.hops, work)?;
        let mut stream = self.connect(socket, receiver, token).await?;
        if let Some(guard) = &self.guard {
            timeout(DEADLINE, guard.verify(attempt.scope, work.parent))
                .await
                .map_err(|_| refused())??;
        }
        authorize()?;
        timeout(DEADLINE, async {
            stream.write_u32(size).await?;
            stream.write_all(&bytes).await?;
            stream.flush().await?;
            Ok((stream, Sha256::digest(&bytes).into()))
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }

    /// Authenticate first, then read one bounded request. No command is run.
    pub async fn read_handoff(
        &self,
        socket: TcpStream,
        sender: &Remote,
        registry: &Mutex<Registry>,
        generation: Uuid,
    ) -> io::Result<Pending> {
        let (pending, _, _) = self
            .read_frame(socket, sender, registry, generation)
            .await?;
        if matches!(pending.frame.kind, Kind::Review) {
            return Err(refused());
        }
        Ok(pending)
    }

    async fn read_frame(
        &self,
        socket: TcpStream,
        sender: &Remote,
        registry: &Mutex<Registry>,
        generation: Uuid,
    ) -> io::Result<(
        Pending,
        [u8; 32],
        tokio_rustls::server::TlsStream<TcpStream>,
    )> {
        let (mut stream, session) = self.accept(socket, sender, registry).await?;
        timeout(DEADLINE, async {
            let version = inspect(registry, |links| {
                if !links.current(&session) {
                    return Err(refused());
                }
                links.version(&session.peer).ok_or_else(refused)
            })
            .await?;
            let (frame, digest) = Frame::read(&mut stream).await?;
            Ok((
                Pending {
                    worker: None,
                    frame,
                    session,
                    version,
                    generation,
                },
                digest,
                stream,
            ))
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> serde_json::Value {
        json!({
            "version":1, "kind":"handoff", "command":Uuid::from_u128(1),
            "person":{"id":Uuid::from_u128(2),"address":"ana@mac"},
            "bots":[{"id":Uuid::from_u128(3),"address":"chief@mac"}],
            "recipient":{"id":Uuid::from_u128(4),"address":"build@nas"},
            "hops":1, "work":{"title":"Review","brief":"Check the build"}
        })
    }

    async fn parse(bytes: &[u8]) -> io::Result<(Frame, [u8; 32])> {
        let mut wire = u32::try_from(bytes.len()).unwrap().to_be_bytes().to_vec();
        wire.extend(bytes);
        Frame::read(&mut wire.as_slice()).await
    }

    #[tokio::test]
    async fn invalid_size_is_refused_before_reading_a_body() {
        for size in [0_u32, 131_073, u32::MAX] {
            let error = Frame::read(&mut size.to_be_bytes().as_slice())
                .await
                .err()
                .unwrap();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
        let error = Frame::read(&mut [0, 0, 0, 2, b'{'].as_slice())
            .await
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[tokio::test]
    async fn review_frames_are_distinct_from_handoffs() {
        let mut body = sample();
        body["kind"] = json!("review");
        let (frame, _) = parse(body.to_string().as_bytes()).await.unwrap();
        assert!(matches!(frame.kind, super::Kind::Review));
        body["unexpected"] = json!(true);
        assert!(parse(body.to_string().as_bytes()).await.is_err());
    }

    #[tokio::test]
    async fn only_named_handoffs_with_bounded_content_are_accepted() {
        let original = sample();
        let body = original.to_string();
        assert!(parse(body.as_bytes()).await.is_ok());
        let duplicate = body.replacen(
            '{',
            r#"{"command":"00000000-0000-0000-0000-000000000002","#,
            1,
        );
        assert!(parse(duplicate.as_bytes()).await.is_err());
        for (pointer, value) in [
            ("/version", json!(2)),
            ("/kind", json!("approve")),
            ("/kind", json!({"handoff":null})),
            ("/command", json!(Uuid::nil())),
            ("/bots", json!([])),
            ("/hops", json!(0)),
            ("/work/title", json!("x".repeat(TITLE_LIMIT + 1))),
            ("/work/brief", json!("x".repeat(TEXT_LIMIT + 1))),
            ("/work/title", json!(" ")),
            ("/work/brief", json!("a\0b")),
            ("/work", json!([null, "title", "brief"])),
            ("/person", json!([Uuid::from_u128(2), "ana@mac"])),
        ] {
            let mut changed = original.clone();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert!(
                parse(changed.to_string().as_bytes()).await.is_err(),
                "{pointer}"
            );
        }
        let mut changed = original;
        changed["work"]["policy"] = json!("allow");
        assert!(parse(changed.to_string().as_bytes()).await.is_err());
    }
}
