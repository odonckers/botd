//! One reviewed proposal per guest slot. Execution and disclosure require separate review.
use botd_domain::{BotId, CommandId, DeviceName};
use botd_protocol::{ErrorCode, RequestBody, ResponseBody, Role, TaskProposal};
use tokio::sync::watch;
use uuid::Uuid;

use crate::{Client, CommandError, Status};

pub(super) fn stable(id: Uuid) -> bool {
    id.get_variant() == uuid::Variant::RFC4122 && matches!(id.get_version_num(), 4 | 7)
}

fn invalid() -> CommandError {
    CommandError::Server {
        code: ErrorCode::Malformed,
        message: "invalid task proposal".into(),
    }
}

fn valid_text(text: &str, limit: usize) -> bool {
    text.len() <= limit
        && !text.trim().is_empty()
        && text
            .chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
}

impl Client {
    /// Reserve a single proposal for a paired guest on the local operator socket.
    pub async fn grant_proposal(
        &self,
        command: CommandId,
        device: DeviceName,
        person: Uuid,
        bot: BotId,
    ) -> Result<TaskProposal, CommandError> {
        if device.is_local()
            || !stable(person)
            || !stable(bot.as_uuid())
            || person == bot.as_uuid()
            || command.as_uuid() == person
            || command.as_uuid() == bot.as_uuid()
        {
            return Err(invalid());
        }
        let body = RequestBody::GrantProposal {
            command,
            device: device.clone(),
            person: person.to_string(),
            bot,
        };
        let slot = self.owner_proposal(command, body).await?;
        if slot.device != device
            || slot.person != person.to_string()
            || slot.bot != bot
            || slot.revoked_at.is_some()
            || slot.submitted_at.is_some()
            || slot.prompt.is_some()
            || slot.run.is_some()
        {
            return Err(CommandError::OutcomeUnknown);
        }
        Ok(slot)
    }

    /// Read the local slot. Any submitted text is untrusted.
    pub async fn read_proposal(&self, command: CommandId) -> Result<TaskProposal, CommandError> {
        self.owner_proposal(command, RequestBody::ReadProposal { command })
            .await
    }

    /// Close the slot without erasing its history.
    pub async fn revoke_proposal(&self, command: CommandId) -> Result<TaskProposal, CommandError> {
        let slot = self
            .owner_proposal(command, RequestBody::RevokeProposal { command })
            .await?;
        if slot.revoked_at.is_none() {
            return Err(CommandError::OutcomeUnknown);
        }
        Ok(slot)
    }

    async fn owner_proposal(
        &self,
        command: CommandId,
        body: RequestBody,
    ) -> Result<TaskProposal, CommandError> {
        let connection = self.owner_socket()?;
        if !stable(command.as_uuid()) {
            return Err(invalid());
        }
        match self.proposal_request(body, connection).await? {
            ResponseBody::Proposal { proposal } if proposal.command == command => Ok(*proposal),
            _ => Err(CommandError::OutcomeUnknown),
        }
    }

    /// Submit as the authenticated guest. An identical retry needs the same
    /// command, bot and exact prompt bytes. Only an acknowledgement is returned.
    pub async fn propose_task(
        &self,
        command: CommandId,
        bot: BotId,
        prompt: String,
    ) -> Result<(), CommandError> {
        let connection = self.guest_proposal(command, bot)?;
        if !valid_text(&prompt, 4096) {
            return Err(invalid());
        }
        let body = RequestBody::ProposeTask {
            command,
            bot,
            prompt,
        };
        match self.proposal_request(body, connection).await? {
            ResponseBody::ProposalReceived { command: received } if command == received => Ok(()),
            _ => Err(CommandError::OutcomeUnknown),
        }
    }

    fn guest_proposal(
        &self,
        command: CommandId,
        bot: BotId,
    ) -> Result<watch::Receiver<Status>, CommandError> {
        let mut connection = self.status();
        let Status::Connected { role, .. } = *connection.borrow_and_update() else {
            return Err(CommandError::NotConnected);
        };
        if role != Role::Guest || self.contact_pin.is_none() {
            return Err(CommandError::Server {
                code: ErrorCode::Forbidden,
                message: "a paired directory guest is required".into(),
            });
        }
        if !stable(command.as_uuid())
            || !stable(bot.as_uuid())
            || command.as_uuid() == bot.as_uuid()
        {
            return Err(invalid());
        }
        Ok(connection)
    }

    /// Fetch just this guest's released text from a single pinned daemon.
    pub async fn read_proposal_answer(
        &self,
        command: CommandId,
        bot: BotId,
    ) -> Result<String, CommandError> {
        let connection = self.guest_proposal(command, bot)?;
        let body = RequestBody::ReadProposalAnswer { command, bot };
        match self.proposal_request(body, connection).await? {
            ResponseBody::ProposalAnswer {
                command: id,
                bot: target,
                answer,
            } if command == id && bot == target && valid_text(&answer.0, 8192) => Ok(answer.0),
            _ => Err(CommandError::OutcomeUnknown),
        }
    }

    /// Inspect a submitted prompt before approving isolated inference.
    pub async fn review_proposal_run(
        &self,
        command: CommandId,
        model: String,
    ) -> Result<ProposalReview<'_>, CommandError> {
        if !valid_model(&model) {
            return Err(invalid());
        }
        self.review_proposal(command, Some(model)).await
    }

    /// Inspect the finished answer before disclosing it to the guest.
    pub async fn review_proposal_release(
        &self,
        command: CommandId,
    ) -> Result<ProposalReview<'_>, CommandError> {
        self.review_proposal(command, None).await
    }

    async fn review_proposal(
        &self,
        command: CommandId,
        model: Option<String>,
    ) -> Result<ProposalReview<'_>, CommandError> {
        let connection = self.owner_socket()?;
        if !stable(command.as_uuid()) {
            return Err(invalid());
        }
        let ResponseBody::Proposal { proposal } = self
            .proposal_request(RequestBody::ReadProposal { command }, connection.clone())
            .await?
        else {
            return Err(invalid());
        };
        if proposal.command != command
            || proposal.revoked_at.is_some()
            || !proposal
                .submitted_at
                .is_some_and(|at| at >= proposal.created_at && at < proposal.expires_at)
            || !proposal
                .prompt
                .as_deref()
                .is_some_and(|text| valid_text(text, 4096))
            || !active(&proposal)
            || if model.is_some() {
                proposal.run.is_some()
            } else {
                !ready_for_release(&proposal)
            }
        {
            return Err(invalid());
        }
        Ok(ProposalReview {
            client: self,
            connection,
            reviewed: proposal,
            model,
        })
    }

    async fn proposal_request(
        &self,
        body: RequestBody,
        connection: watch::Receiver<Status>,
    ) -> Result<ResponseBody, CommandError> {
        let answer = self.request_on(body, connection.clone()).await;
        if connection.has_changed().unwrap_or(true) {
            return Err(CommandError::OutcomeUnknown);
        }
        match answer {
            Err(CommandError::Server {
                code: ErrorCode::Internal | ErrorCode::Unavailable,
                ..
            }) => Err(CommandError::OutcomeUnknown),
            Err(CommandError::Server { code, .. }) => Err(CommandError::Server {
                code,
                message: "task proposal refused".into(),
            }),
            other => other,
        }
    }
}

fn valid_model(model: &str) -> bool {
    (1..=128).contains(&model.len())
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
}

fn active(slot: &TaskProposal) -> bool {
    std::time::UNIX_EPOCH.elapsed().is_ok_and(|elapsed| {
        u128::try_from(slot.expires_at.0).is_ok_and(|expiry| elapsed.as_millis() < expiry)
    })
}

fn ready_for_release(slot: &TaskProposal) -> bool {
    slot.run.as_ref().is_some_and(|run| {
        valid_model(&run.model)
            && slot.submitted_at.is_some_and(|at| at <= run.started_at)
            && run
                .finished_at
                .is_some_and(|end| end >= run.started_at && end < slot.expires_at)
            && run
                .answer
                .as_deref()
                .is_some_and(|answer| valid_text(answer, 8192))
            && run.released_at.is_none()
    })
}

/// A single-use owner decision bound to the connection used for review.
pub struct ProposalReview<'a> {
    client: &'a Client,
    connection: watch::Receiver<Status>,
    reviewed: Box<TaskProposal>,
    model: Option<String>,
}

impl ProposalReview<'_> {
    /// Display the entire untrusted record before requesting confirmation.
    pub fn reviewed(&self) -> &TaskProposal {
        &self.reviewed
    }

    /// Selected inference model. For release the model is already in the record.
    pub fn requested_model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Send the exact review once. Reconcile any uncertainty by reading the slot.
    pub async fn confirm(self) -> Result<TaskProposal, CommandError> {
        if self.connection.has_changed().unwrap_or(true) {
            return Err(CommandError::NotConnected);
        }
        if !active(&self.reviewed) {
            return Err(invalid());
        }
        let mut expected = self.reviewed;
        let reviewed = expected.clone();
        let body = match &self.model {
            Some(model) => RequestBody::RunProposal {
                reviewed,
                model: model.clone(),
            },
            None => RequestBody::ReleaseProposal { reviewed },
        };
        let ResponseBody::Proposal { proposal } =
            self.client.proposal_request(body, self.connection).await?
        else {
            return Err(CommandError::OutcomeUnknown);
        };
        let run = proposal.run.as_ref().ok_or(CommandError::OutcomeUnknown)?;
        if let Some(model) = self.model {
            let failed = run.answer.is_none()
                && run.released_at.is_none()
                && proposal.submitted_at.is_some_and(|at| at <= run.started_at)
                && run
                    .finished_at
                    .is_some_and(|at| at >= run.started_at && at < proposal.expires_at);
            if run.model != model || !(failed || ready_for_release(&proposal)) {
                return Err(CommandError::OutcomeUnknown);
            }
            expected.run.clone_from(&proposal.run);
        } else {
            let prior = expected.run.as_mut().ok_or(CommandError::OutcomeUnknown)?;
            let at = run.released_at.ok_or(CommandError::OutcomeUnknown)?;
            if at >= expected.expires_at || prior.finished_at.is_none_or(|end| end > at) {
                return Err(CommandError::OutcomeUnknown);
            }
            prior.released_at = Some(at);
        }
        if expected != proposal {
            return Err(CommandError::OutcomeUnknown);
        }
        Ok(*proposal)
    }
}
