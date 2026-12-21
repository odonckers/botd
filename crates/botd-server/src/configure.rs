//! `configure`: the person's change to a setting, a bot's file or a soul.
//!
//! The person's change is made as asked. A bot's agent changes settings with
//! the `configure` command of `botd`, which is answered as the bot's tool and
//! checked against its access (see [`crate::agent_command`]).

use botd_config::value::{Avatar, Scalar};
use botd_domain::{ConfigChange, Origin};
use botd_engine::{Engine, FormEdit, ToolError};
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

pub(crate) async fn dispatch(
    engine: &Engine,
    caller: Caller,
    by: Option<Origin>,
    slot: &tokio::sync::Mutex<Option<botd_engine::BotForm>>,
    request: botd_protocol::RequestBody,
) -> Result<ResponseBody, (ErrorCode, String)> {
    use botd_protocol::{BotSettingEdit, BotSettings, RequestBody};
    if let RequestBody::Configure { change } = request {
        return answer(engine, caller, by, change).await;
    }
    let origin = person(caller, by)?;
    let mut slot = slot.lock().await;
    match request {
        RequestBody::ReadBotSettings { bot } => {
            let form = engine
                .read_bot_settings(bot)
                .await
                .map_err(|e| form_error(&e))?;
            let settings = BotSettings {
                bot,
                revision: form.revision.clone(),
                description: form.description.clone(),
                avatar: Some(botd_protocol::AvatarSetting {
                    value: form.avatar.map(|v| v.as_str().to_owned()),
                    choices: Avatar::ALL.iter().map(|v| (*v).to_owned()).collect(),
                }),
            };
            *slot = Some(form);
            Ok(ResponseBody::BotSettings { settings })
        }
        RequestBody::SaveBotSettings {
            bot,
            expected_revision,
            edits,
        } => {
            let form = slot.take().ok_or_else(|| {
                (
                    ErrorCode::ConfigConflict,
                    "Read the bot settings again.".to_owned(),
                )
            })?;
            let edit = match edits.as_slice() {
                [BotSettingEdit::SetDescription { value }] => {
                    FormEdit::Description(Some(value.clone()))
                }
                [BotSettingEdit::ClearDescription] => FormEdit::Description(None),
                [BotSettingEdit::SetAvatar { value }] => {
                    FormEdit::Avatar(Some(Avatar::parse_str(value).map_err(|_| {
                        (
                            ErrorCode::InvalidConfig,
                            "Choose a supported animation.".to_owned(),
                        )
                    })?))
                }
                [BotSettingEdit::ClearAvatar] => FormEdit::Avatar(None),
                _ => {
                    return Err((
                        ErrorCode::InvalidConfig,
                        "Submit one supported edit.".into(),
                    ));
                }
            };
            engine
                .save_bot_settings(origin, form, bot, &expected_revision, edit)
                .await
                .map_err(|e| form_error(&e))?;
            Ok(ResponseBody::BotSettingsSaved)
        }
        _ => unreachable!(),
    }
}

fn form_error(error: &botd_engine::ConfigError) -> (ErrorCode, String) {
    use botd_engine::ConfigError;
    let code = match error {
        ConfigError::Stale(_) => ErrorCode::ConfigConflict,
        ConfigError::Invalid(_) | ConfigError::Usage(_) => ErrorCode::InvalidConfig,
        ConfigError::Unavailable => ErrorCode::Unavailable,
        ConfigError::Forbidden(_) => ErrorCode::Forbidden,
    };
    (code, "Refresh the bot settings before editing.".into())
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
