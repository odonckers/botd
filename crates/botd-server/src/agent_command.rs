//! `agent_command`: a bot's agent runs a command of `botd`.
//!
//! The agent is known by the thread of the harness process its connection
//! comes from, so the call is the bot's own. The server does no checking of
//! its own: it hands the tool to the engine, as the endpoint does, which
//! checks the call against the bot's `[access]` and holds it for the person
//! where `ask_before` says so. What is left here is the wire code of each
//! kind of refusal, in one place.

use botd_engine::{AgentTool, Engine, ToolError};
use botd_protocol::{ErrorCode, ResponseBody};
use serde_json::Value;

use crate::Caller;

/// Answers an `agent_command` request for the caller the connection was
/// accepted as. A caller that is no agent with a known thread changes
/// nothing.
pub(crate) async fn answer(
    engine: &Engine,
    caller: Caller,
    tool: &str,
    arguments: Value,
) -> Result<ResponseBody, (ErrorCode, String)> {
    let Caller::Agent {
        thread: Some(thread),
    } = caller
    else {
        return Err((
            ErrorCode::Forbidden,
            "botd cannot tell which bot is asking, so it does nothing".to_owned(),
        ));
    };
    let Some(tool) = AgentTool::command(tool) else {
        return Err((
            ErrorCode::Malformed,
            format!("`{tool}` is not a command of `botd`."),
        ));
    };
    match engine.call_tool(thread, tool, Some(arguments)).await {
        Ok(result) => Ok(ResponseBody::CommandResult { result }),
        Err(error) => Err(code(&error)),
    }
}

/// The wire code that says what kind of refusal `error` is.
pub(crate) fn code(error: &ToolError) -> (ErrorCode, String) {
    let code = match error {
        ToolError::Refused(_) => ErrorCode::Forbidden,
        ToolError::Invalid(_) => ErrorCode::Malformed,
        ToolError::InvalidConfig(_) => ErrorCode::InvalidConfig,
        ToolError::ProjectNotFound(_) => ErrorCode::ProjectNotFound,
        ToolError::Unavailable => ErrorCode::Unavailable,
    };
    (code, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_of_refusal_has_its_own_wire_code() {
        let code_of = |error: ToolError| code(&error).0;
        let said = || "x".to_owned();
        assert_eq!(code_of(ToolError::Refused(said())), ErrorCode::Forbidden);
        assert_eq!(code_of(ToolError::Invalid(said())), ErrorCode::Malformed);
        assert_eq!(
            code_of(ToolError::InvalidConfig(said())),
            ErrorCode::InvalidConfig
        );
        assert_eq!(
            code_of(ToolError::ProjectNotFound(said())),
            ErrorCode::ProjectNotFound
        );
        assert_eq!(code_of(ToolError::Unavailable), ErrorCode::Unavailable);
    }
}
