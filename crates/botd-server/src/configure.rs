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

pub(crate) type FormSlot =
    tokio::sync::Mutex<Option<(botd_engine::BotForm, botd_protocol::ThreadDefaults)>>;

pub(crate) async fn dispatch(
    context: &crate::connection::Context,
    caller: Caller,
    by: Option<Origin>,
    slot: &FormSlot,
    request: botd_protocol::RequestBody,
) -> Result<ResponseBody, (ErrorCode, String)> {
    use botd_protocol::{BotSettings, RequestBody};
    let engine = &context.engine;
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
                atomic_description_avatar: true,
                avatar: Some(botd_protocol::AvatarSetting {
                    value: form.avatar.map(|v| v.as_str().to_owned()),
                    choices: Avatar::ALL.iter().map(|v| (*v).to_owned()).collect(),
                }),
            };
            *slot = Some((form, context.info.get().defaults));
            Ok(ResponseBody::BotSettings { settings })
        }
        RequestBody::PreviewBotModel {
            bot,
            expected_revision,
            choice,
        } => {
            let conflict = || {
                (
                    ErrorCode::ConfigConflict,
                    "Read the bot settings again.".to_owned(),
                )
            };
            let (form, defaults) = slot.as_ref().ok_or_else(conflict)?;
            let current = engine
                .checked_bot_profile(
                    form,
                    bot,
                    &expected_revision,
                    defaults.profile.as_ref(),
                    &defaults.model,
                )
                .await
                .map_err(|e| form_error(&e))?;
            let info = context.info.get();
            if &info.defaults != defaults {
                return Err(conflict());
            }
            let replace_thread = preview(&info, &current, choice)?;
            Ok(ResponseBody::BotModelImpact {
                bot,
                replace_thread,
            })
        }
        RequestBody::SaveBotSettings {
            bot,
            expected_revision,
            edits,
        } => {
            let (form, _) = slot.take().ok_or_else(|| {
                (
                    ErrorCode::ConfigConflict,
                    "Read the bot settings again.".to_owned(),
                )
            })?;
            let edit = parse_edits(edits)?;
            engine
                .save_bot_settings(origin, form, bot, &expected_revision, edit)
                .await
                .map_err(|e| form_error(&e))?;
            Ok(ResponseBody::BotSettingsSaved)
        }
        _ => unreachable!(),
    }
}

fn preview(
    info: &botd_protocol::ServerInfo,
    current: &botd_domain::ProfileId,
    choice: botd_protocol::ModelPreviewChoice,
) -> Result<bool, (ErrorCode, String)> {
    use botd_config::value::ModelRef;
    use botd_protocol::ModelPreviewChoice;
    let unavailable = || {
        (
            ErrorCode::Unavailable,
            "Profile unavailable on this server.".into(),
        )
    };
    let invalid = || {
        (
            ErrorCode::InvalidConfig,
            "Choose a profile and model.".into(),
        )
    };
    let target = match choice {
        ModelPreviewChoice::OptionsOnly => current.clone(),
        ModelPreviewChoice::Inherit => info.defaults.profile.clone().ok_or_else(unavailable)?,
        ModelPreviewChoice::Select { model } => {
            if model.chars().count() > 8000 || model.chars().any(char::is_control) {
                return Err(invalid());
            }
            let selection = ModelRef::parse_str(&model).map_err(|_| invalid())?;
            let (profile, _) = selection.parts().ok_or_else(invalid)?;
            botd_domain::ProfileId(profile.into())
        }
    };
    if ![current, &target]
        .iter()
        .all(|id| info.profiles.iter().any(|p| &p.profile == *id))
    {
        return Err(unavailable());
    }
    Ok(&target != current)
}

fn parse_edits(edits: Vec<botd_protocol::BotSettingEdit>) -> Result<FormEdit, (ErrorCode, String)> {
    use botd_protocol::BotSettingEdit::{ClearAvatar, ClearDescription, SetAvatar, SetDescription};
    // The outer option tracks presence, the inner option distinguishes set from clear.
    let (mut description, mut avatar) = (None, None);
    let invalid = || {
        (
            ErrorCode::InvalidConfig,
            "Submit each supported field at most once.".to_owned(),
        )
    };
    for edit in edits {
        match edit {
            SetDescription { value } if description.is_none() => description = Some(Some(value)),
            ClearDescription if description.is_none() => description = Some(None),
            SetAvatar { value } if avatar.is_none() => {
                avatar = Some(Some(Avatar::parse_str(&value).map_err(|_| {
                    (
                        ErrorCode::InvalidConfig,
                        "Choose a supported animation.".to_owned(),
                    )
                })?));
            }
            ClearAvatar if avatar.is_none() => avatar = Some(None),
            _ => return Err(invalid()),
        }
    }
    match (description, avatar) {
        (Some(description), Some(avatar)) => Ok(FormEdit::Presentation {
            description,
            avatar,
        }),
        (Some(value), None) => Ok(FormEdit::Description(value)),
        (None, Some(value)) => Ok(FormEdit::Avatar(value)),
        (None, None) => Err(invalid()),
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
    fn model_preview_cannot_assume_a_profile_when_none_is_registered() {
        use botd_protocol::ModelPreviewChoice::{Inherit, OptionsOnly, Select};
        let dir = tempfile::tempdir().unwrap();
        let paths = botd_config::XdgPaths::resolve(dir.path(), |_| None).unwrap();
        let config = botd_config::load(&botd_config::Sources {
            paths: &paths,
            project_root: None,
            env: &[],
            flags: &[],
        })
        .unwrap()
        .config;
        let info =
            crate::info::server_info(&config, &crate::info::identity(&config), &[], dir.path());
        let old = botd_domain::ProfileId("old".into());
        for choice in [
            OptionsOnly,
            Inherit,
            Select {
                model: "old/model".into(),
            },
        ] {
            assert_eq!(
                preview(&info, &old, choice).unwrap_err().0,
                ErrorCode::Unavailable
            );
        }
    }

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
