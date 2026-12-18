//! `configure`: a change to a setting, a bot's file or a soul.
//!
//! The person's change is made as asked. A bot's agent is known by the
//! thread of the provider process its connection comes from, so its change is
//! the bot's: the engine checks it against the bot's `[access]` table, holds
//! it for the person where the table says so, and writes it by the bot.

use botd_domain::{ConfigChange, Origin, ThreadId};
use botd_engine::{ConfigError, Engine};
use botd_protocol::{ErrorCode, ResponseBody};

use crate::Caller;

/// Who a `configure` request is made as.
#[derive(Debug, PartialEq)]
enum Asker {
    /// The person, with the origin the server names for them.
    Person(Origin),
    /// A bot's agent, by the thread of the provider process it runs in.
    Agent(ThreadId),
}

/// Who asks, for the caller the connection was accepted as: only an operator
/// is the person, and only an agent with a known thread is a bot's. A caller
/// botd cannot tell changes nothing.
fn asker(caller: Caller, by: Option<Origin>) -> Result<Asker, (ErrorCode, String)> {
    match (caller, by) {
        (Caller::Operator, Some(by)) => Ok(Asker::Person(by)),
        (
            Caller::Agent {
                thread: Some(thread),
            },
            _,
        ) => Ok(Asker::Agent(thread)),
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
    let outcome = match asker(caller, by)? {
        Asker::Person(by) => engine.configure_as_person(by, change).await,
        Asker::Agent(thread) => engine.configure_for_agent(thread, change).await,
    }
    .map_err(|e| code(&e))?;
    Ok(ResponseBody::Configured { outcome })
}

/// The wire code that says what kind of failure `error` is: a change that is
/// not valid is `invalid_config` whoever asked, and one the asker's access
/// does not allow is `forbidden`.
fn code(error: &ConfigError) -> (ErrorCode, String) {
    let code = match &error {
        ConfigError::Invalid(_) | ConfigError::Usage(_) | ConfigError::Stale(_) => {
            ErrorCode::InvalidConfig
        }
        ConfigError::Forbidden(_) => ErrorCode::Forbidden,
        ConfigError::Unavailable => ErrorCode::Unavailable,
    };
    (code, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_has_its_own_wire_code_whoever_asked() {
        let code_of = |error: ConfigError| code(&error).0;
        assert_eq!(
            code_of(ConfigError::Invalid("x".to_owned())),
            ErrorCode::InvalidConfig
        );
        assert_eq!(
            code_of(ConfigError::Usage("x".to_owned())),
            ErrorCode::InvalidConfig
        );
        assert_eq!(
            code_of(ConfigError::Stale("x".to_owned())),
            ErrorCode::InvalidConfig
        );
        assert_eq!(
            code_of(ConfigError::Forbidden("x".to_owned())),
            ErrorCode::Forbidden
        );
        assert_eq!(code_of(ConfigError::Unavailable), ErrorCode::Unavailable);
    }

    #[test]
    fn only_an_operator_is_the_person_and_only_a_known_agent_is_a_bot() {
        let by = botd_engine::testing::origin();
        assert_eq!(
            asker(Caller::Operator, Some(by.clone())).unwrap(),
            Asker::Person(by.clone())
        );
        let thread = ThreadId::from_u128(7);
        assert_eq!(
            asker(
                Caller::Agent {
                    thread: Some(thread)
                },
                None
            )
            .unwrap(),
            Asker::Agent(thread)
        );
        // An agent never passes for the person, whatever origin it carries.
        for (caller, by) in [
            (Caller::Observer, Some(by.clone())),
            (Caller::Observer, None),
            (Caller::Operator, None),
            (Caller::Agent { thread: None }, Some(by)),
            (Caller::Agent { thread: None }, None),
        ] {
            let (code, _) = asker(caller, by).unwrap_err();
            assert_eq!(code, ErrorCode::Forbidden, "{caller:?}");
        }
    }
}
