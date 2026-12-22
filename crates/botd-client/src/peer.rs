//! Local, connection-bound review of staged handoffs.

use botd_domain::{Address, CommandId, TaskId};
use botd_protocol::{ErrorCode, RequestBody, ResponseBody, Role};
use tokio::sync::watch;

use crate::{Client, CommandError, Status};

/// Untrusted content. Show it only to the operator, with terminal escapes quoted.
pub struct PeerTaskDetails {
    pub task: TaskId,
    /// The person followed by the delegating bots, in order.
    pub from: Vec<Address>,
    pub recipient: Address,
    /// The parent on the sending daemon, if any.
    pub parent: Option<TaskId>,
    pub title: String,
    pub brief: String,
}

/// One review. Drop it to cancel. Another review replaces this one on the server.
pub struct PeerTaskReview<'a> {
    client: &'a Client,
    connection: watch::Receiver<Status>,
    review: CommandId,
    details: PeerTaskDetails,
}

impl Client {
    /// Requests a private preview on a local operator connection.
    pub async fn review_peer_task(&self, task: TaskId) -> Result<PeerTaskReview<'_>, CommandError> {
        let mut connection = self.status();
        let Status::Connected { role, .. } = *connection.borrow_and_update() else {
            return Err(CommandError::NotConnected);
        };
        if !self.local_routes_only || role != Role::Operator {
            return Err(CommandError::Server {
                code: ErrorCode::Forbidden,
                message: "peer review requires a local operator".into(),
            });
        }
        let response = self
            .request_on(RequestBody::ReviewPeerTask { task }, connection.clone())
            .await?;
        if connection.has_changed().unwrap_or(true) {
            return Err(CommandError::NotConnected);
        }
        match response {
            ResponseBody::PeerTaskReview {
                task: received,
                review,
                from,
                recipient,
                parent,
                title,
                brief,
            } if received == task && !review.as_uuid().is_nil() && from.len() >= 2 => {
                Ok(PeerTaskReview {
                    client: self,
                    connection,
                    review,
                    details: PeerTaskDetails {
                        task,
                        from,
                        recipient,
                        parent,
                        title,
                        brief,
                    },
                })
            }
            _ => Err(CommandError::Server {
                code: ErrorCode::Malformed,
                message: "invalid peer review response".into(),
            }),
        }
    }
}

impl PeerTaskReview<'_> {
    /// The exact request this decision will address.
    pub fn details(&self) -> &PeerTaskDetails {
        &self.details
    }

    /// Records operator intent once. This grants no execution rights.
    /// Reconcile an unknown outcome with the daemon. Never replay this decision.
    pub async fn decide(self, approve: bool) -> Result<(), CommandError> {
        let task = self.details.task;
        let body = RequestBody::DecidePeerTask {
            task,
            review: self.review,
            approve,
        };
        // The connection owner checks this original watch version at dequeue.
        match self.client.request_on(body, self.connection).await {
            Err(CommandError::Server {
                code: ErrorCode::Internal,
                ..
            }) => Err(CommandError::OutcomeUnknown),
            Err(error) => Err(error),
            Ok(ResponseBody::PeerTaskDecision {
                task: received,
                approved,
            }) if received == task && approved == approve => Ok(()),
            _ => Err(CommandError::OutcomeUnknown),
        }
    }
}
