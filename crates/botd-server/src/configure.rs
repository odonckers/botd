//! `configure`: a change to a setting, a bot's file or a soul.
//!
//! The person's change is made as asked. A bot's agent is known by the
//! thread of the provider process its connection comes from, so its change is
//! the bot's: the engine checks it against the bot's `[access]` table, holds
//! it for the person where the table says so, and writes it by the bot.

use botd_domain::{ConfigChange, Origin};
use botd_engine::{ConfigError, Engine};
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
            .map_err(|e| code(&e))?,
        (
            Caller::Agent {
                thread: Some(thread),
            },
            _,
        ) => engine
            .configure_for_agent(thread, change)
            .await
            .map_err(|e| code(&e))?,
        _ => {
            return Err((
                ErrorCode::Forbidden,
                "botd cannot tell who is asking, so it changes nothing".to_owned(),
            ));
        }
    };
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
}
