//! A fresh presentation of an already confirmed assignment. Neither the
//! ordinary handoff listener nor the result channel accepts this prefix.
use super::super::result::assignment;
use super::{
    DEADLINE, Endpoint, Frame, Handoff, Hops, Kind, Pending, Registry, Remote, WorkerReview,
    inspect, refused,
};
use crate::links::outbox::ResultIntake;
use botd_domain::{CommandId, TaskId};
use botd_engine::PeerError;
use std::{io, sync::Mutex};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use uuid::Uuid;

const PRESENT: &[u8; 8] = b"worker/1";

fn unavailable(_: io::Error) -> PeerError {
    PeerError::Unavailable
}

impl ResultIntake<'_> {
    /// The trusted service must first show the original assignment and
    /// destination and obtain a separate explicit local confirmation. Never
    /// infer a start, a receipt or a result from success. No automatic retry.
    pub async fn present_worker(
        &self,
        command: CommandId,
        expected: TaskId,
        socket: TcpStream,
        local: &Endpoint,
        receiver: &Remote,
        token: &[u8; 32],
    ) -> Result<(), PeerError> {
        let attempt = async {
            let (task, generation) = self.target(command).await?;
            if task.task_id() != expected {
                return Err(PeerError::Conflict);
            }
            let digest = assignment(&task, &local.local.authority, &receiver.authority)?;
            let hops = u32::try_from(task.scope.bots.len()).map_err(|_| PeerError::Conflict)?;
            let work = Handoff {
                parent: task.parent,
                title: task.title,
                brief: task.brief,
            };
            let (size, bytes) =
                Frame::encode(Kind::Handoff, command, &task.scope, Hops::new(hops), &work)
                    .map_err(unavailable)?;
            let mut stream = local
                .connect(socket, receiver, token)
                .await
                .map_err(unavailable)?;
            stream.write_all(PRESENT).await.map_err(unavailable)?;
            stream.flush().await.map_err(unavailable)?;
            let mut echo = [0; 8];
            stream.read_exact(&mut echo).await.map_err(unavailable)?;
            if &echo != PRESENT {
                return Err(PeerError::Conflict);
            }
            if let Some(guard) = &local.guard {
                guard
                    .verify(&task.scope, work.parent)
                    .await
                    .map_err(unavailable)?;
            }
            self.confirm(command, generation).await?;
            let payload = [&digest[..], &size.to_be_bytes(), &bytes].concat();
            stream.write_all(&payload).await.map_err(unavailable)?;
            stream.shutdown().await.map_err(unavailable)
        };
        timeout(DEADLINE, attempt)
            .await
            .unwrap_or(Err(PeerError::Unavailable))
            .inspect_err(
                |reason| tracing::warn!(%command, ?reason, "peer worker presentation failed"),
            )
    }
}

impl Endpoint {
    pub(in crate::links::transport) async fn read_worker(
        &self,
        socket: TcpStream,
        sender: &Remote,
        registry: &Mutex<Registry>,
        generation: Uuid,
    ) -> io::Result<(Pending, [u8; 32])> {
        timeout(DEADLINE, async {
            let (mut stream, session) = self.accept(socket, sender, registry).await?;
            let mut prefix = [0; 8];
            stream.read_exact(&mut prefix).await?;
            if &prefix != PRESENT {
                return Err(refused());
            }
            let version = inspect(registry, |links| {
                if !links.current(&session) {
                    return Err(refused());
                }
                links.version(&session.peer).ok_or_else(refused)
            })
            .await?;
            stream.write_all(PRESENT).await?;
            stream.flush().await?;
            let mut digest = [0; 32];
            stream.read_exact(&mut digest).await?;
            let (frame, _) = Frame::read(&mut stream).await?;
            if !matches!(frame.kind, Kind::Handoff) || stream.read(&mut [0]).await? != 0 {
                return Err(refused());
            }
            Ok((
                Pending {
                    worker: None,
                    frame,
                    session,
                    version,
                    generation,
                },
                digest,
            ))
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }
}

impl WorkerReview {
    pub(in crate::links::transport) fn check_assignment(
        &self,
        digest: &[u8; 32],
        sender: &Remote,
        local: &Endpoint,
    ) -> Result<(), PeerError> {
        let expected = assignment(self.0.request()?, &sender.authority, &local.local.authority)?;
        if *digest != expected {
            return Err(PeerError::Conflict);
        }
        Ok(())
    }
}
