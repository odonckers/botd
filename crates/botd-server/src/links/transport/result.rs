//! A single owner-selected exchange on a fresh connection. The sender
//! requests only its confirmed assignment. No inbound task or action can
//! start this path. No summary is released until both journals are spent.
use super::{DEADLINE, Endpoint, Remote};
use crate::links::{
    decisions::{WorkerRelease, WorkerSummary, check_summary},
    outbox::ResultIntake,
};
use botd_domain::{CommandId, Origin, federation::Authority};
use botd_engine::{Engine, PeerError, PeerTask};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use uuid::Uuid;

const PULL: &[u8; 8] = b"result/1";
const READY: u8 = 1;
type Result<T> = std::result::Result<T, PeerError>;

fn unavailable(_: std::io::Error) -> PeerError {
    PeerError::Unavailable
}

// Neither endpoint decodes an identity or an assignment from the wire.
pub(super) fn assignment(
    task: &PeerTask,
    sender: &Authority,
    receiver: &Authority,
) -> Result<[u8; 32]> {
    let binding = task.binding.ok_or(PeerError::Conflict)?;
    if sender.issuer != task.delivery.issuer
        || sender.key_fingerprint != binding.sender_key
        || receiver.key_fingerprint != binding.receiver_key
        || task.scope.person.address.daemon_name() != &sender.name
        || task.scope.recipient.address.daemon_name() != &receiver.name
        || task.scope.recipient.principal.issuer != receiver.issuer
    {
        return Err(PeerError::Conflict);
    }
    let bytes = serde_json::to_vec(&(
        "botd-result/1",
        task.delivery.issuer,
        task.delivery.command,
        task.task_id(),
        binding,
        &task.scope,
        task.parent.ok_or(PeerError::Conflict)?,
        &task.title,
        &task.brief,
    ))
    .map_err(|_| PeerError::Conflict)?;
    Ok(Sha256::digest(bytes).into())
}

impl WorkerRelease {
    /// Use a dedicated accepted socket for this owner-confirmed release.
    /// Success means the bytes were written. It cannot prove display.
    pub async fn send_once(
        self,
        engine: &Engine,
        by: &Origin,
        socket: TcpStream,
        local: &Endpoint,
        sender: &Remote,
    ) -> Result<()> {
        let attempt = async {
            let (request, _) = self.approved(engine, by).await?;
            let digest = assignment(request, &sender.authority, &local.local.authority)?;
            let registry = self.registry()?;
            let (mut stream, session) = local
                .accept(socket, sender, registry)
                .await
                .map_err(unavailable)?;
            let mut pull = [0; 40];
            stream.read_exact(&mut pull).await.map_err(unavailable)?;
            if &pull[..8] != PULL || pull[8..] != digest {
                return Err(PeerError::Conflict);
            }
            let current = || {
                let guard = registry.try_lock().map_err(|_| PeerError::Unavailable)?;
                if !guard.current(&session) {
                    return Err(PeerError::Conflict);
                }
                Ok(())
            };
            let (_, offer) = self.approved(engine, by).await?;
            let metadata = [
                &digest[..],
                offer.start.as_uuid().as_bytes(),
                offer.release.as_uuid().as_bytes(),
            ]
            .concat();
            current()?;
            stream.write_all(&metadata).await.map_err(unavailable)?;
            stream.flush().await.map_err(unavailable)?;
            if stream.read_u8().await.map_err(unavailable)? != READY {
                return Err(PeerError::Conflict);
            }
            let mut accepted = [0; 16];
            stream
                .read_exact(&mut accepted)
                .await
                .map_err(unavailable)?;
            if accepted != *offer.release.as_uuid().as_bytes() {
                return Err(PeerError::Conflict);
            }
            let (_, approved) = self.approved(engine, by).await?;
            let size = u16::try_from(approved.text.len()).map_err(|_| PeerError::Conflict)?;
            let body = [&size.to_be_bytes()[..], approved.text.as_bytes()].concat();
            current()?;
            tracing::info!(release = %approved.release, "sending approved peer summary");
            stream.write_all(&body).await.map_err(unavailable)?;
            stream.flush().await.map_err(unavailable)
        };
        timeout(DEADLINE, attempt)
            .await
            .unwrap_or(Err(PeerError::Unavailable))
            .inspect_err(|reason| tracing::warn!(?reason, "peer summary send failed"))
    }
}

impl ResultIntake<'_> {
    /// The owner supplies the original assignment and a fresh socket.
    /// Only display the summary as inert text. Do not retry a lost result.
    pub async fn receive_once(
        mut self,
        command: CommandId,
        socket: TcpStream,
        local: &Endpoint,
        receiver: &Remote,
        token: &[u8; 32],
        show: impl FnOnce(WorkerSummary<'_>) -> Result<()>,
    ) -> Result<()> {
        let attempt = async {
            let (task, generation) = self.target(command).await?;
            let digest = assignment(&task, &local.local.authority, &receiver.authority)?;
            let mut stream = local
                .connect(socket, receiver, token)
                .await
                .map_err(unavailable)?;
            if let Some(guard) = &local.guard {
                guard
                    .verify(&task.scope, task.parent)
                    .await
                    .map_err(unavailable)?;
            }
            self.confirm(command, generation).await?;
            stream.write_all(PULL).await.map_err(unavailable)?;
            stream.write_all(&digest).await.map_err(unavailable)?;
            stream.flush().await.map_err(unavailable)?;
            let mut echoed = [0; 32];
            stream.read_exact(&mut echoed).await.map_err(unavailable)?;
            if echoed != digest {
                return Err(PeerError::Conflict);
            }
            let mut ids = [0; 32];
            stream.read_exact(&mut ids).await.map_err(unavailable)?;
            let id = |bytes: &[u8]| {
                Uuid::from_slice(bytes)
                    .map(CommandId::from_uuid)
                    .map_err(|_| PeerError::Conflict)
            };
            let start = id(&ids[..16])?;
            let release = id(&ids[16..])?;
            if start == release
                || [start, release]
                    .into_iter()
                    .any(|i| i.as_uuid().is_nil() || i == command)
            {
                return Err(PeerError::Conflict);
            }
            if let Some(guard) = &local.guard {
                guard
                    .verify(&task.scope, task.parent)
                    .await
                    .map_err(unavailable)?;
            }
            self.reserve(&task, start, release, Some(generation))
                .await?;
            tracing::info!(%command, %release, "peer summary intake reserved");
            self.confirm(command, generation).await?;
            if let Some(guard) = &local.guard {
                guard
                    .verify(&task.scope, task.parent)
                    .await
                    .map_err(unavailable)?;
            }
            stream.write_u8(READY).await.map_err(unavailable)?;
            stream
                .write_all(release.as_uuid().as_bytes())
                .await
                .map_err(unavailable)?;
            stream.flush().await.map_err(unavailable)?;
            let size = stream.read_u16().await.map_err(unavailable)?;
            if !(1..=16_384).contains(&size) {
                return Err(PeerError::Conflict);
            }
            let mut bytes = vec![0; usize::from(size)];
            stream.read_exact(&mut bytes).await.map_err(unavailable)?;
            let text = std::str::from_utf8(&bytes).map_err(|_| PeerError::Conflict)?;
            check_summary(text)?;
            if let Some(guard) = &local.guard {
                guard
                    .verify(&task.scope, task.parent)
                    .await
                    .map_err(unavailable)?;
            }
            self.display(command, generation, || {
                show(WorkerSummary {
                    binding: task.binding.ok_or(PeerError::Conflict)?,
                    delivery: task.delivery,
                    scope: &task.scope,
                    task: task.task_id(),
                    parent: task.parent.ok_or(PeerError::Conflict)?,
                    start,
                    release,
                    text,
                })
            })
            .await
        };
        timeout(DEADLINE, attempt)
            .await
            .unwrap_or(Err(PeerError::Unavailable))
            .inspect_err(|reason| tracing::warn!(%command, ?reason, "peer summary intake failed"))
    }
}
