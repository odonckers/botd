//! `configure`: a change to a setting, a bot's file or a soul.
//!
//! The person's change is made as asked. A bot's agent is known by the
//! thread of the provider process its connection comes from, so its change is
//! the bot's: the engine checks it against the bot's `[access]` table, holds
//! it for the person where the table says so, and writes it by the bot.

use botd_domain::{ConfigChange, Origin};
use botd_engine::{Engine, ToolError};
use botd_protocol::{ErrorCode, ResponseBody};

use crate::Caller;

/// Answers a `configure` request for the caller the connection was
/// accepted as. `by` is the person's origin, which only an operator has.
pub(crate) async fn answer(
    engine: &Engine,
    caller: Caller,
    by: Option<Origin>,
    change: ConfigChange,
) -> Result<ResponseBody, (ErrorCode, String)> {
    let outcome = match (caller, by) {
        (Caller::Operator, Some(by)) => engine
            .configure_as_person(by, change)
            .await
            .map_err(|why| (ErrorCode::InvalidConfig, why))?,
        (
            Caller::Agent {
                thread: Some(thread),
            },
            _,
        ) => engine
            .configure_for_agent(thread, change)
            .await
            .map_err(|error| match error {
                ToolError::Refused(why) => (ErrorCode::Forbidden, why),
                ToolError::Unavailable => (ErrorCode::Unavailable, error.to_string()),
            })?,
        _ => {
            return Err((
                ErrorCode::Forbidden,
                "botd cannot tell who is asking, so it changes nothing".to_owned(),
            ));
        }
    };
    Ok(ResponseBody::Configured { outcome })
}
