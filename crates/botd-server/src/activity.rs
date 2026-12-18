//! The activity log requests: who a caller reads as, and the error a failed
//! read is told as.

use botd_domain::{ActivityBound, ActivityQuery};
use botd_engine::{ActivityError, ActivityViewer, Engine};
use botd_protocol::{ErrorCode, ResponseBody};

use crate::Caller;

/// Who a caller reads the log as. The operator reads everything. An agent
/// reads its own session, and the agent of a bot's standing thread reads as
/// the bot when the bot oversees others, which the engine works out from the
/// bot's file at the time of the request. An agent whose thread is unknown
/// and an observer read nothing: `None`.
pub(crate) async fn viewer(engine: &Engine, caller: Caller) -> Option<ActivityViewer> {
    match caller {
        Caller::Operator => Some(ActivityViewer::Admin),
        Caller::Agent { thread } => match thread {
            Some(thread) => Some(engine.activity_viewer(thread).await),
            None => None,
        },
        Caller::Observer => None,
    }
}

/// Answers a query for the caller, as the caller and no one else.
///
/// An agent's questions to the log take turns on its connection, which
/// `turn` holds, so a connection that sends many holds one place in the line
/// and not all of it. The operator's do not wait: it has a reader of its own.
pub(crate) async fn query(
    engine: &Engine,
    caller: Caller,
    turn: &tokio::sync::Mutex<()>,
    query: ActivityQuery,
) -> Result<ResponseBody, (ErrorCode, String)> {
    let Some(viewer) = viewer(engine, caller).await else {
        let message = "the server does not know which thread this agent runs, so it cannot \
                       say what the agent may read";
        return Err((ErrorCode::Forbidden, message.to_owned()));
    };
    let _turn = match caller {
        Caller::Agent { .. } => Some(turn.lock().await),
        Caller::Operator | Caller::Observer => None,
    };
    let answer = engine
        .read_activity(viewer, query)
        .await
        .map_err(|e| (code(&e), e.to_string()))?;
    Ok(ResponseBody::Activity { answer })
}

/// Prunes for the operator. The role table has already decided who may.
pub(crate) async fn prune(
    engine: &Engine,
    before: ActivityBound,
) -> Result<ResponseBody, (ErrorCode, String)> {
    let steps = engine
        .prune_activity(before)
        .await
        .map_err(|e| (code(&e), e.to_string()))?;
    Ok(ResponseBody::Pruned { steps })
}

/// The error code a failed read or prune is told as.
pub(crate) fn code(error: &ActivityError) -> ErrorCode {
    match error {
        ActivityError::Invalid(_) => ErrorCode::InvalidQuery,
        ActivityError::NotReadOnly(_) => ErrorCode::NotReadOnly,
        ActivityError::TimedOut => ErrorCode::TimedOut,
        ActivityError::Unavailable(_) => ErrorCode::LogUnavailable,
        ActivityError::TooLarge => ErrorCode::TooLarge,
        ActivityError::Storage(_) => ErrorCode::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_failure_has_a_code_of_its_own() {
        let said = |e: ActivityError| code(&e);
        assert_eq!(
            said(ActivityError::Invalid(String::new())),
            ErrorCode::InvalidQuery
        );
        assert_eq!(
            said(ActivityError::NotReadOnly(String::new())),
            ErrorCode::NotReadOnly
        );
        assert_eq!(said(ActivityError::TimedOut), ErrorCode::TimedOut);
        assert_eq!(
            said(ActivityError::Unavailable(String::new())),
            ErrorCode::LogUnavailable
        );
        assert_eq!(said(ActivityError::TooLarge), ErrorCode::TooLarge);
    }
}
