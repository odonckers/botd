//! Local, connection-bound review of staged handoffs.

use botd_domain::{Address, CommandId, TaskId, Timestamp};
use botd_protocol::{ErrorCode, RequestBody, ResponseBody, Role};
use tokio::sync::watch;

use crate::{Client, CommandError, Status};

/// The local operator's recorded intent. This grants no execution rights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerDecisionStatus {
    pub task: TaskId,
    /// Compare with [`PeerTaskReview::review_id`] to identify the exact review.
    pub review: CommandId,
    pub approved: bool,
    /// Unix milliseconds when the decision was recorded.
    pub at: Timestamp,
}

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
    fn peer_connection(&self) -> Result<watch::Receiver<Status>, CommandError> {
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
        Ok(connection)
    }

    /// Read this operator's final decision without creating or consuming a review.
    /// An error never establishes denial or permits a retry of the decision.
    pub async fn read_peer_decision(
        &self,
        task: TaskId,
    ) -> Result<PeerDecisionStatus, CommandError> {
        let connection = self.peer_connection()?;
        let response = self
            .request_on(RequestBody::ReadPeerDecision { task }, connection.clone())
            .await;
        if connection.has_changed().unwrap_or(true) {
            return Err(CommandError::OutcomeUnknown);
        }
        match response {
            Ok(ResponseBody::PeerDecisionStatus {
                task: received,
                review,
                approved,
                at,
            }) if received == task && !review.as_uuid().is_nil() && at.0 >= 0 => {
                Ok(PeerDecisionStatus {
                    task,
                    review,
                    approved,
                    at,
                })
            }
            Err(CommandError::Server {
                code: ErrorCode::Internal,
                ..
            })
            | Ok(_) => Err(CommandError::OutcomeUnknown),
            Err(error) => Err(error),
        }
    }

    /// Requests a private preview on a local operator connection.
    pub async fn review_peer_task(&self, task: TaskId) -> Result<PeerTaskReview<'_>, CommandError> {
        let connection = self.peer_connection()?;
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
    /// Show before deciding so a lost answer can be reconciled with [`Client::read_peer_decision`].
    pub fn review_id(&self) -> CommandId {
        self.review
    }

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

/// A previously confirmed receipt or one new opportunity to approve a handoff.
pub enum PeerSend<'a> {
    Confirmed(TaskId),
    Review(PeerSendReview<'a>),
}

/// A dispatch challenge bound to the original local operator connection.
/// Dropping the review sends nothing.
pub struct PeerSendReview<'a> {
    client: &'a Client,
    connection: watch::Receiver<Status>,
    parent: TaskId,
    command: CommandId,
    review: CommandId,
    summary: String,
}

impl Client {
    /// Check the local sender's outbox or review a proposed dispatch. Use
    /// the same parent and command when reconciling an uncertain receipt.
    pub async fn review_peer_send(
        &self,
        parent: TaskId,
        command: CommandId,
    ) -> Result<PeerSend<'_>, CommandError> {
        let connection = self.peer_connection()?;
        if !self.single_socket {
            return Err(CommandError::Server {
                code: ErrorCode::Forbidden,
                message: "peer dispatch requires one local socket".into(),
            });
        }
        let malformed = || CommandError::Server {
            code: ErrorCode::Malformed,
            message: "invalid peer dispatch review".into(),
        };
        if parent.as_uuid().is_nil() || command.as_uuid().is_nil() {
            return Err(malformed());
        }
        let response = self
            .request_on(
                RequestBody::ReviewPeerSend { parent, command },
                connection.clone(),
            )
            .await?;
        if connection.has_changed().unwrap_or(true) {
            return Err(CommandError::NotConnected);
        }
        match response {
            ResponseBody::PeerSent {
                parent: source,
                command: id,
                task,
            } if source == parent && id == command && !task.as_uuid().is_nil() => {
                Ok(PeerSend::Confirmed(task))
            }
            ResponseBody::PeerSendReview {
                parent: source,
                command: id,
                review,
                summary,
            } if source == parent
                && id == command
                && !review.as_uuid().is_nil()
                && !summary.trim().is_empty()
                && !summary.chars().any(|c| c != '\n' && c.is_control()) =>
            {
                Ok(PeerSend::Review(PeerSendReview {
                    client: self,
                    connection,
                    parent,
                    command,
                    review,
                    summary,
                }))
            }
            _ => Err(malformed()),
        }
    }
}

impl PeerSendReview<'_> {
    /// The server's private handoff summary. Show only to the operator.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// This attempt's single-use challenge.
    pub fn review_id(&self) -> CommandId {
        self.review
    }

    /// Submit once after explicit consent. On uncertainty request a fresh
    /// review of the same parent and command. Never replay the challenge.
    pub async fn send(self) -> Result<TaskId, CommandError> {
        let body = RequestBody::SendPeerTask {
            parent: self.parent,
            command: self.command,
            review: self.review,
        };
        match self.client.request_on(body, self.connection).await {
            Ok(ResponseBody::PeerSent {
                parent,
                command,
                task,
            }) if parent == self.parent && command == self.command && !task.as_uuid().is_nil() => {
                Ok(task)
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
