//! A presentation and a result pull require different confirmations.
//! Neither can be reconciled using an ordinary cached receipt.
use super::{
    Client, CommandError, CommandId, ErrorCode, RequestBody, ResponseBody, Status, TaskId, watch,
};
use botd_protocol::{PeerWorkerAction, ReleasedText};

/// One local, connection-bound owner review. Dropping it cancels the action.
pub struct PeerWorkerReview<'a> {
    client: &'a Client,
    connection: watch::Receiver<Status>,
    parent: TaskId,
    command: CommandId,
    task: TaskId,
    action: PeerWorkerAction,
    review: CommandId,
    summary: ReleasedText,
}

/// A successful write is not evidence of a remote worker start.
pub enum PeerWorkerOutcome {
    Presented,
    /// Untrusted text for local display only. Never retry a lost result.
    Received {
        start: CommandId,
        release: CommandId,
        text: ReleasedText,
    },
}

impl Client {
    /// Ask the local daemon to verify a confirmed outbox entry without dialing.
    pub async fn review_peer_worker(
        &self,
        parent: TaskId,
        command: CommandId,
        task: TaskId,
        action: PeerWorkerAction,
    ) -> Result<PeerWorkerReview<'_>, CommandError> {
        let connection = self.owner_socket()?;
        let malformed = || CommandError::Server {
            code: ErrorCode::Malformed,
            message: "invalid peer worker review".into(),
        };
        if parent.as_uuid().is_nil() || command.as_uuid().is_nil() || task.as_uuid().is_nil() {
            return Err(malformed());
        }
        let response = self
            .request_on(
                RequestBody::ReviewPeerWorker {
                    parent,
                    command,
                    task,
                    action,
                },
                connection.clone(),
            )
            .await?;
        if connection.has_changed().unwrap_or(true) {
            return Err(CommandError::NotConnected);
        }
        match response {
            ResponseBody::PeerWorkerReview {
                parent: p,
                command: c,
                task: t,
                action: a,
                review,
                summary,
            } if (p, c, t, a) == (parent, command, task, action)
                && !review.as_uuid().is_nil()
                && !summary.0.trim().is_empty()
                && !summary.0.chars().any(|ch| ch.is_control() && ch != '\n') =>
            {
                Ok(PeerWorkerReview {
                    client: self,
                    connection,
                    parent,
                    command,
                    task,
                    action,
                    review,
                    summary,
                })
            }
            _ => Err(malformed()),
        }
    }
}

impl PeerWorkerReview<'_> {
    /// Render this as untrusted data on the local owner's trusted terminal.
    pub fn summary(&self) -> &str {
        &self.summary.0
    }

    pub fn review_id(&self) -> CommandId {
        self.review
    }

    /// Call only after independent, explicit confirmation of this action.
    pub async fn confirm(self) -> Result<PeerWorkerOutcome, CommandError> {
        let body = RequestBody::ConfirmPeerWorker {
            parent: self.parent,
            command: self.command,
            task: self.task,
            action: self.action,
            review: self.review,
        };
        let ids = (self.parent, self.command, self.task);
        match self.client.request_on(body, self.connection).await {
            Ok(ResponseBody::PeerWorkerPresented {
                parent,
                command,
                task,
            }) if self.action == PeerWorkerAction::Present && (parent, command, task) == ids => {
                Ok(PeerWorkerOutcome::Presented)
            }
            Ok(ResponseBody::PeerWorkerResult {
                parent,
                command,
                task,
                start,
                release,
                text,
            }) if self.action == PeerWorkerAction::Receive
                && (parent, command, task) == ids
                && start != release
                && [start, release]
                    .iter()
                    .all(|id| !id.as_uuid().is_nil() && *id != command)
                && text.0.len() <= 16_384
                && !text.0.trim().is_empty()
                && !text
                    .0
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t')) =>
            {
                Ok(PeerWorkerOutcome::Received {
                    start,
                    release,
                    text,
                })
            }
            Err(
                error @ (CommandError::NotConnected
                | CommandError::Server {
                    code: ErrorCode::Forbidden,
                    ..
                }),
            ) => Err(error),
            _ => Err(CommandError::OutcomeUnknown),
        }
    }
}
