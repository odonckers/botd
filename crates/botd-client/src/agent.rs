//! What a bot's agent sends: the commands of `botd`.

use botd_protocol::{RequestBody, ResponseBody};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Client, CommandError, unexpected};

impl Client {
    /// Runs the command of `botd` that `tool` names, as the bot an agent runs
    /// for, and reads what it answers as `R`: `configure`, `start_session`,
    /// `list_sessions`, `read_session`, `message_session` or `stop_session`,
    /// whose types and names the domain holds. The call is checked against
    /// the bot's access and may wait in the decision queue for the person,
    /// which the answer says. A refusal is an error whose message says why.
    /// Only an agent may.
    pub async fn command<A: Serialize, R: DeserializeOwned>(
        &self,
        tool: &str,
        arguments: &A,
    ) -> Result<R, CommandError> {
        let arguments = serde_json::to_value(arguments).map_err(|e| internal(&e))?;
        let body = RequestBody::AgentCommand {
            tool: tool.to_owned(),
            arguments,
        };
        match self.request(body).await? {
            ResponseBody::CommandResult { result } => {
                serde_json::from_value(result).map_err(|e| internal(&e))
            }
            other => Err(unexpected(&other)),
        }
    }
}

fn internal(error: &serde_json::Error) -> CommandError {
    CommandError::Server {
        code: botd_protocol::ErrorCode::Internal,
        message: format!("the command does not fit its type: {error}"),
    }
}
