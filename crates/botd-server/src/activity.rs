//! The activity log requests: who a caller reads as, and the shapes the
//! engine and the wire speak.

use botd_domain::ThreadId;
use botd_engine::{
    ActivityAnswer as Found, ActivityError, ActivityFilter, ActivityOrder, ActivityQuery as Ask,
    ActivityViewer, Engine,
};
use botd_protocol::{
    ActivityAnswer, ActivityOrder as WireOrder, ActivityOrderBy as WireBy, ActivityQuery,
    ErrorCode, ResponseBody, Role, SpanRow,
};
use serde_json::{Value, json};

use crate::Caller;

/// Who a caller reads the log as. The operator reads everything, and an
/// agent reads its own session. An agent whose thread is unknown, an
/// observer and a caller the server did not identify read nothing: `None`.
pub(crate) fn viewer(role: Role, thread: Option<ThreadId>) -> Option<ActivityViewer> {
    match (role, thread) {
        (Role::Operator, _) => Some(ActivityViewer::Admin),
        (Role::Agent, Some(thread)) => Some(ActivityViewer::Session {
            id: thread.to_string(),
        }),
        _ => None,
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
    let Some(viewer) = viewer(caller.role, caller.thread) else {
        let message = "the server does not know which thread this agent runs, so it cannot \
                       say what the agent may read";
        return Err((ErrorCode::Forbidden, message.to_owned()));
    };
    let _turn = match caller.role {
        Role::Agent => Some(turn.lock().await),
        _ => None,
    };
    let found = engine
        .read_activity(viewer, ask(query))
        .await
        .map_err(|e| (code(&e), e.to_string()))?;
    let answer = answer(found).map_err(|message| (ErrorCode::Internal, message))?;
    Ok(ResponseBody::Activity { answer })
}

/// Prunes for the operator. The role table has already decided who may.
pub(crate) async fn prune(
    engine: &Engine,
    before: String,
) -> Result<ResponseBody, (ErrorCode, String)> {
    let steps = engine
        .prune_activity(before)
        .await
        .map_err(|e| (code(&e), e.to_string()))?;
    Ok(ResponseBody::Pruned { steps })
}

/// The engine's form of a wire query.
pub(crate) fn ask(query: ActivityQuery) -> Ask {
    match query {
        ActivityQuery::Filter(f) => Ask::Filter(ActivityFilter {
            bot: f.bot,
            session: f.session,
            thread: f.thread,
            task: f.task,
            kinds: f.kind,
            since: f.since,
            until: f.until,
            grep: f.grep,
            order: match f.order {
                WireOrder::Asc => ActivityOrder::Asc,
                WireOrder::Desc => ActivityOrder::Desc,
            },
            order_by: match f.order_by {
                WireBy::At => botd_engine::ActivityOrderBy::At,
                WireBy::Written => botd_engine::ActivityOrderBy::Written,
            },
            limit: f.limit,
            after: f.after,
            spans: f.spans,
            open: f.open,
        }),
        ActivityQuery::Show { id } => Ask::Show(id),
        ActivityQuery::Sql { statement, limit } => Ask::Sql { statement, limit },
    }
}

/// The wire form of an answer. A row or span the typed shape cannot hold
/// is an error the caller sees as an internal one, not a dropped row.
pub(crate) fn answer(answer: Found) -> Result<ActivityAnswer, String> {
    Ok(match answer {
        Found::Rows { rows, next } => ActivityAnswer::Rows {
            rows: rows.into_iter().map(typed).collect::<Result<_, _>>()?,
            next,
        },
        Found::Spans { spans, next } => ActivityAnswer::Spans {
            spans: spans.into_iter().map(typed).collect::<Result<_, _>>()?,
            next,
        },
        Found::Row(mut row) => {
            // A listing says whether a row has a body; a row in full has it.
            let has = |key: &str| row.get(key).is_some_and(|v| !v.is_null());
            let has_body = has("body") || has("body_attachment");
            row["has_body"] = json!(has_body);
            ActivityAnswer::Row {
                row: Box::new(typed(row)?),
            }
        }
        Found::Span(span) => ActivityAnswer::Span {
            span: Box::new(typed::<SpanRow>(span)?),
        },
        Found::Sql {
            columns,
            rows,
            truncated,
        } => ActivityAnswer::Sql {
            columns,
            rows,
            truncated,
        },
    })
}

fn typed<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value)
        .map_err(|e| format!("a row of the log has an unexpected shape: {e}"))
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

    /// The operator reads everything and an agent its own thread. Anyone
    /// else, and an agent the ledger names no thread for, reads nothing.
    #[test]
    fn a_caller_reads_as_its_role_says() {
        let thread = ThreadId::from_u128(0xabc);
        assert_eq!(viewer(Role::Operator, None), Some(ActivityViewer::Admin));
        assert_eq!(
            viewer(Role::Agent, Some(thread)),
            Some(ActivityViewer::Session {
                id: thread.to_string()
            })
        );
        assert_eq!(viewer(Role::Agent, None), None);
        assert_eq!(viewer(Role::Observer, Some(thread)), None);
        assert_eq!(viewer(Role::Unknown, Some(thread)), None);
    }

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

    #[test]
    fn a_row_shown_in_full_says_it_has_a_body() {
        let row = json!({
            "id": "00000000-0000-8000-8000-000000000001",
            "at": "2026-06-01T00:00:00+00:00",
            "kind": "prompt.sent",
            "phase": "point",
            "origin": {"by": "user"},
            "summary": "hi",
            "body": {"text": "hello"},
        });
        let ActivityAnswer::Row { row } = answer(Found::Row(row)).unwrap() else {
            panic!("a row");
        };
        assert!(row.has_body);
        assert_eq!(row.body, Some(json!({"text": "hello"})));
    }

    #[test]
    fn a_row_of_an_unexpected_shape_is_an_error_and_not_a_dropped_row() {
        let answered = answer(Found::Rows {
            rows: vec![json!({"nothing": true})],
            next: None,
        });
        assert!(answered.unwrap_err().contains("unexpected shape"));
    }
}
