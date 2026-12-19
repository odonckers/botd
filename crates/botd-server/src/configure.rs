//! `configure`: the person's change to a setting, a bot's file or a soul.
//!
//! The person's change is made as asked. A bot's agent changes settings with
//! the `configure` command of `botd`, which is answered as the bot's tool and
//! checked against its access (see [`crate::agent_command`]).

use botd_domain::{ConfigChange, Origin};
use botd_engine::{Engine, ToolError};
use botd_protocol::{ErrorCode, ResponseBody};

use crate::Caller;
use crate::agent_command::code;

/// The person's origin, for the caller the connection was accepted as: only
/// an operator is the person. A caller botd cannot tell for the person
/// changes nothing.
fn person(caller: Caller, by: Option<Origin>) -> Result<Origin, (ErrorCode, String)> {
    match (caller, by) {
        (Caller::Operator, Some(by)) => Ok(by),
        _ => Err((
            ErrorCode::Forbidden,
            "botd cannot tell who is asking, so it changes nothing".to_owned(),
        )),
    }
}

/// Answers a `configure` request for the caller the connection was
/// accepted as. `by` is the person's origin, which only an operator has.
pub(crate) async fn answer(
    engine: &Engine,
    caller: Caller,
    by: Option<Origin>,
    change: ConfigChange,
) -> Result<ResponseBody, (ErrorCode, String)> {
    engine
        .configure_as_person(person(caller, by)?, change)
        .await
        .map(|outcome| ResponseBody::Configured { outcome })
        .map_err(|error| code(&ToolError::from(error)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_operator_with_an_origin_is_the_person() {
        let by = botd_engine::testing::origin();
        assert_eq!(
            person(Caller::Operator, Some(by.clone())).unwrap(),
            by.clone()
        );
        // An agent never passes for the person, whatever origin it carries.
        for (caller, by) in [
            (Caller::Observer, Some(by.clone())),
            (Caller::Observer, None),
            (Caller::Operator, None),
            (
                Caller::Agent {
                    thread: Some(botd_domain::ThreadId::from_u128(7)),
                },
                Some(by.clone()),
            ),
            (Caller::Agent { thread: None }, Some(by)),
            (Caller::Agent { thread: None }, None),
        ] {
            let (code, _) = person(caller, by).unwrap_err();
            assert_eq!(code, ErrorCode::Forbidden, "{caller:?}");
        }
    }
}
