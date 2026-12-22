//! One reviewed proposal per guest slot. No operation starts work.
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

fn valid_prompt(text: &str) -> bool {
    text.len() <= 4096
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
            || !valid_prompt(&prompt)
        {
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
