//! Handing a bot a thought: what a client's `capture` does.
//!
//! A capture lives on its bot's stream. Storing one commits `CaptureStored`
//! with the effect that puts it in the standing thread's inbox, so the
//! thought is durable the moment the call returns, whether or not the bot's
//! thread is running or the bot is busy. It stays among the bot's unfiled
//! captures until the bot files it.

use botd_domain::{BotEngineCommand, BotId, BotName, CommandId, InboxId, ProjectSelector};
use botd_store::Outcome;
use uuid::Uuid;

use crate::tasks::SubmitError;
use crate::{Engine, EngineError, effects, stream};

const NAMESPACE: Uuid = Uuid::from_u128(0x7479_7433_2d63_6170_7400_0000_0000_0001);

/// A thought a client hands a bot.
#[derive(Clone, Debug)]
pub struct CaptureRequest {
    pub bot: BotName,
    /// The thought, in the person's words.
    pub text: String,
    /// The project a task made from the thought runs in.
    pub project: Option<ProjectSelector>,
}

/// The capture a bot took, and the bot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Captured {
    pub capture: InboxId,
    pub bot: BotId,
}

impl Engine {
    /// Hands a bot a thought. The capture's id comes from `command`, so
    /// sending the same request again stores nothing more and answers the
    /// same capture.
    pub async fn capture(
        &self,
        command: CommandId,
        request: CaptureRequest,
    ) -> Result<Captured, SubmitError> {
        if effects::is_derived(command) {
            return Err(EngineError::ReservedCommandId(command).into());
        }
        let bot = self.bot_named(&request.bot).await?;
        let project = match &request.project {
            Some(selector) => Some(self.resolve_project(selector).await?),
            None => None,
        };
        let capture = InboxId::from_uuid(Uuid::new_v5(&NAMESPACE, command.as_uuid().as_bytes()));
        let fact = BotEngineCommand::StoreCapture {
            capture,
            text: request.text,
            project,
        };
        match stream::bot_fact(&self.shared, bot, command, move |s| s.decide(&fact)).await? {
            Outcome::Accepted { .. } => Ok(Captured { capture, bot }),
            Outcome::Rejected(rejection) => Err(SubmitError::Rejected(rejection)),
        }
    }
}
