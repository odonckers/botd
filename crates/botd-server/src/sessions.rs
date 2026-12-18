//! `sessions`: a bot's agent opens a plain session or lists them.
//!
//! Only an agent asks, as the bot it runs for: the person opens a session
//! with a thread command. The agent is known by the thread of the harness
//! process its connection comes from, and the engine checks the call against
//! the bot's `sessions` key and holds it for the person where `ask_before`
//! says so.

use botd_domain::SessionCall;
use botd_engine::{Engine, SessionError};
use botd_protocol::{ErrorCode, ResponseBody};

use crate::Caller;

/// Answers a `sessions` request for the caller the connection was accepted
/// as. A caller that is no agent with a known thread changes nothing.
pub(crate) async fn answer(
    engine: &Engine,
    caller: Caller,
    call: SessionCall,
) -> Result<ResponseBody, (ErrorCode, String)> {
    let Caller::Agent {
        thread: Some(thread),
    } = caller
    else {
        return Err((
            ErrorCode::Forbidden,
            "botd cannot tell which bot is asking, so it opens nothing".to_owned(),
        ));
    };
    match engine.sessions_for_agent(thread, call).await {
        Ok(outcome) => Ok(ResponseBody::Sessions { outcome }),
        Err(error) => Err(code(&error)),
    }
}

/// The wire code that says what kind of failure `error` is.
fn code(error: &SessionError) -> (ErrorCode, String) {
    let code = match error {
        SessionError::Forbidden(_) => ErrorCode::Forbidden,
        SessionError::Invalid(_) => ErrorCode::Malformed,
        SessionError::ProjectNotFound(_) => ErrorCode::ProjectNotFound,
        SessionError::Unavailable => ErrorCode::Unavailable,
    };
    (code, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_has_its_own_wire_code() {
        let code_of = |error: SessionError| code(&error).0;
        assert_eq!(
            code_of(SessionError::Forbidden("x".to_owned())),
            ErrorCode::Forbidden
        );
        assert_eq!(
            code_of(SessionError::Invalid("x".to_owned())),
            ErrorCode::Malformed
        );
        assert_eq!(
            code_of(SessionError::ProjectNotFound("x".to_owned())),
            ErrorCode::ProjectNotFound
        );
        assert_eq!(code_of(SessionError::Unavailable), ErrorCode::Unavailable);
    }
}
