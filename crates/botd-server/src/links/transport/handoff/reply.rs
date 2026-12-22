//! One success-only receipt on the request's authenticated TLS connection.
use super::{DEADLINE, Endpoint, Handoff, Receiver, Remote, malformed, refused};
use crate::links::{Binding, Registry};
use botd_domain::federation::{Attempt, Delivery, Policy};
use botd_domain::{CommandId, TaskId};
use botd_engine::{Engine, PeerError, PeerReceipt, PeerTask};
use std::io;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::server::TlsStream;

const SIZE: usize = 68;

fn acceptance(command: CommandId, task: TaskId, digest: &[u8; 32]) -> [u8; SIZE] {
    let mut frame = [0; SIZE];
    frame[..4].copy_from_slice(b"BDA1");
    frame[4..20].copy_from_slice(command.as_uuid().as_bytes());
    frame[20..36].copy_from_slice(task.as_uuid().as_bytes());
    frame[36..].copy_from_slice(digest);
    frame
}

async fn verify(stream: &mut (impl AsyncRead + Unpin), expected: &[u8; SIZE]) -> io::Result<()> {
    let mut reply = [0; SIZE];
    stream.read_exact(&mut reply).await?;
    // rustls rejects EOF without close_notify. Do not accept a valid prefix.
    if &reply != expected || stream.read(&mut [0]).await? != 0 {
        return Err(malformed());
    }
    Ok(())
}

/// An authenticated frame bound to its original connection.
pub struct Incoming {
    stream: TlsStream<TcpStream>,
    digest: [u8; 32],
    receiver: Receiver,
}

/// A single opportunity to answer. Dropping this value does not undo the commit.
pub struct PreparedReply {
    stream: TlsStream<TcpStream>,
    digest: [u8; 32],
    receipt: PeerReceipt<Receiver>,
}

// A stalled queue read must not consume the full receipt deadline.
// Only the caller can stage the result. A late database read has no effect.
async fn bounded_review<T>(
    read: impl Future<Output = Result<T, PeerError>>,
) -> Result<T, PeerError> {
    timeout(std::time::Duration::from_secs(2), read)
        .await
        .map_err(|_| PeerError::Unavailable)?
}

impl Incoming {
    pub(in crate::links::transport) fn bind_listener(
        &mut self,
        generation: uuid::Uuid,
        live: std::sync::Weak<()>,
    ) -> io::Result<()> {
        if self.receiver.frame.generation != generation {
            return Err(refused());
        }
        self.receiver.listener = Some(live);
        Ok(())
    }

    pub(in crate::links) fn review_only(&self) -> bool {
        matches!(self.receiver.frame.frame.kind, super::Kind::Review)
    }

    pub(in crate::links) async fn existing(
        self,
        engine: &Engine,
        local: &Binding,
    ) -> Result<super::Review, PeerError> {
        if !self.review_only()
            || self
                .receiver
                .links
                .try_lock()
                .map_err(|_| PeerError::Unavailable)?
                .state
                .local
                != *local
        {
            return Err(PeerError::Conflict);
        }
        bounded_review(engine.review_peer(self.receiver))
            .await
            .map(super::Review)
    }

    /// Only the authenticated frame is shared with the local queue verifier.
    /// The connection and response remain owned by a single prepared reply.
    pub(in crate::links) async fn commit_for_review(
        self,
        engine: &Engine,
        local: &Binding,
    ) -> Result<(PreparedReply, Result<super::Review, PeerError>), PeerError> {
        let receiver = self.receiver.clone();
        if receiver
            .links
            .try_lock()
            .map_err(|_| PeerError::Unavailable)?
            .state
            .local
            != *local
        {
            return Err(PeerError::Conflict);
        }
        let reply = self.commit(engine).await?;
        let review = bounded_review(engine.review_peer(receiver))
            .await
            .map(super::Review);
        Ok((reply, review))
    }

    pub async fn commit(self, engine: &Engine) -> Result<PreparedReply, PeerError> {
        if self.review_only() {
            return Err(PeerError::Conflict);
        }
        let receipt = engine
            .accept_peer_for_reply(self.receiver)
            .await
            .inspect_err(|reason| {
                tracing::warn!(?reason, "peer submission not accepted");
            })?;
        Ok(PreparedReply {
            stream: self.stream,
            digest: self.digest,
            receipt,
        })
    }
}

impl PreparedReply {
    /// A refusal leaves no application bytes on the wire.
    pub async fn send(mut self) -> io::Result<()> {
        timeout(DEADLINE, async {
            let (command, task) = self.receipt.authorize_reply().map_err(|reason| {
                tracing::warn!(?reason, "peer receipt withheld");
                refused()
            })?;
            self.stream
                .write_all(&acceptance(command, task, &self.digest))
                .await?;
            self.stream.shutdown().await
        })
        .await
        .map_err(|_| io::ErrorKind::TimedOut)?
    }
}

impl Endpoint {
    /// Keep the request's authenticated connection for the acceptance reply.
    pub async fn receive_handoff(
        &self,
        socket: TcpStream,
        sender: &Remote,
        links: Arc<Mutex<Registry>>,
        policy: Arc<Mutex<Policy>>,
    ) -> io::Result<Incoming> {
        let generation = policy.try_lock().map_err(|_| refused())?.generation;
        let (frame, digest, stream) = self.read_frame(socket, sender, &links, generation).await?;
        Ok(Incoming {
            stream,
            digest,
            receiver: Receiver {
                listener: None,
                frame: Arc::new(frame),
                links,
                policy,
            },
        })
    }

    /// Returns the durable task ID only on a matching acceptance. Repeat the
    /// unchanged request under current policy if the result is uncertain.
    pub async fn request_handoff(
        &self,
        socket: TcpStream,
        receiver: &Remote,
        token: &[u8; 32],
        policy: &Policy,
        attempt: &Attempt<'_>,
        work: &Handoff,
    ) -> io::Result<TaskId> {
        let (mut stream, digest) = self
            .write_handoff(
                socket,
                receiver,
                token,
                policy,
                attempt,
                (super::Kind::Handoff, work),
            )
            .await?;
        let task = PeerTask::task_id_for(Delivery {
            issuer: self.local.authority.issuer,
            command: attempt.command,
        });
        let expected = acceptance(attempt.command, task, &digest);
        timeout(DEADLINE, verify(&mut stream, &expected))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)??;
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stalled_queue_read_is_unavailable_before_the_receipt_deadline() {
        let outcome = timeout(DEADLINE, bounded_review::<()>(std::future::pending())).await;
        assert_eq!(outcome.unwrap(), Err(PeerError::Unavailable));
    }

    #[tokio::test]
    async fn only_one_exact_acceptance_matches_the_sent_request() {
        let expected = acceptance(CommandId::from_u128(1), TaskId::from_u128(2), &[3; 32]);
        assert_eq!(&expected[..4], b"BDA1");
        assert_eq!(&expected[4..20], &1_u128.to_be_bytes());
        assert_eq!(&expected[20..36], &2_u128.to_be_bytes());
        assert_eq!(&expected[36..], &[3; 32]);
        verify(&mut expected.as_slice(), &expected).await.unwrap();
        for n in 0..SIZE {
            assert!(verify(&mut &expected[..n], &expected).await.is_err());
            let mut wrong = expected;
            wrong[n] ^= 1;
            assert!(verify(&mut wrong.as_slice(), &expected).await.is_err());
        }
        let mut extra = expected.to_vec();
        extra.push(0);
        assert!(verify(&mut extra.as_slice(), &expected).await.is_err());
    }
}
