//! The task requests: `submit_task` names the bot and the project, `read_task`
//! answers from the read model, `bot_command` goes to the bot's stream. Each
//! maps the engine's answer to the wire's.

use botd_domain::{BotCommand, BotId, BotName, CommandId, ProjectSelector, Rejection, TaskId};
use botd_engine::{Outcome, SubmitError, TaskRequest};
use botd_protocol::{CallId, ErrorCode, ResponseBody, ResponseFrame, ServerFrame};
use tokio::sync::oneshot;

use crate::connection::{Context, answer, engine_code, error};
use crate::hub;

/// What a request to hand a bot work says.
pub(crate) struct Draft {
    pub(crate) prompt: String,
    pub(crate) bot: Option<BotName>,
    pub(crate) project: Option<ProjectSelector>,
    pub(crate) title: Option<String>,
    pub(crate) after: Vec<botd_domain::TaskLink>,
}

/// Hands a bot the work. A request that names no bot goes to the server's
/// default bot.
pub(crate) async fn submit(
    context: &Context,
    id: CallId,
    by: botd_domain::Origin,
    command: CommandId,
    draft: Draft,
) -> ServerFrame {
    let Draft {
        prompt,
        bot,
        project,
        title,
        after,
    } = draft;
    let named = match bot {
        Some(bot) => bot,
        None => match default_bot(context) {
            Ok(bot) => bot,
            Err(message) => return error(id, ErrorCode::NoDefaultBot, message),
        },
    };
    let request = TaskRequest {
        bot: named,
        prompt,
        title,
        project,
        after,
    };
    match context.engine.submit_task(command, by, request).await {
        Ok(submitted) => ServerFrame::Response(ResponseFrame {
            id,
            body: ResponseBody::TaskSubmitted {
                task: submitted.task,
                bot: submitted.bot,
            },
        }),
        Err(e) => {
            let (code, message) = failure(&e);
            error(id, code, message)
        }
    }
}

/// One task, in full, from the read model.
pub(crate) async fn read(context: &Context, id: CallId, task: TaskId) -> ServerFrame {
    let (reply, rx) = oneshot::channel();
    let _ = context.hub.send(hub::Msg::ReadTask { task, reply });
    match rx.await.ok().flatten() {
        Some(detail) => ServerFrame::Response(ResponseFrame {
            id,
            body: ResponseBody::Task {
                task: Box::new(detail),
            },
        }),
        None => error(
            id,
            ErrorCode::NoSuchTask,
            format!("no task has the id {task}"),
        ),
    }
}

/// A command for a bot, such as cancelling one of its tasks.
pub(crate) async fn command(
    context: &Context,
    id: CallId,
    by: botd_domain::Origin,
    bot: BotId,
    command_id: CommandId,
    command: BotCommand,
) -> ServerFrame {
    match context
        .engine
        .bot_command(bot, command_id, by, command)
        .await
    {
        Ok(Outcome::Rejected(Rejection::NotCreated)) => error(
            id,
            ErrorCode::NoSuchBot,
            format!("the server has no bot with the id {bot}"),
        ),
        outcome => answer(id, outcome),
    }
}

/// The server's default bot, or the sentence that says there is none.
pub(crate) fn default_bot(context: &Context) -> Result<BotName, String> {
    let name = context.info.get().default_bot.ok_or_else(|| {
        "the server has no default bot; name one with `bot`, or set `[bots] default`".to_owned()
    })?;
    BotName::new(&name).map_err(|e| format!("the default bot `{name}` is not a bot name: {e}"))
}

/// The wire's code for a submit or a capture that failed, and the sentence
/// for it.
pub(crate) fn failure(error: &SubmitError) -> (ErrorCode, String) {
    let code = match error {
        SubmitError::NoSuchBot { .. } => ErrorCode::NoSuchBot,
        SubmitError::ProjectNotFound(_) => ErrorCode::ProjectNotFound,
        SubmitError::Rejected {
            rejection: Rejection::EmptyMessage | Rejection::TooLong { .. },
            ..
        } => ErrorCode::Malformed,
        // The command id was used for other work: the client's to change.
        SubmitError::Rejected {
            rejection: Rejection::AlreadyExists,
            ..
        } => ErrorCode::CommandIdTaken,
        SubmitError::Rejected { .. } => ErrorCode::Unavailable,
        SubmitError::Engine(e) => engine_code(e),
    };
    (code, error.to_string())
}

#[cfg(test)]
mod tests {
    use botd_engine::{EngineError, Handed};

    use super::*;

    #[test]
    fn a_failed_submit_gets_the_code_the_page_names() {
        let known = || SubmitError::NoSuchBot {
            name: BotName::new("writer").unwrap(),
            known: vec!["chief".to_owned()],
        };
        let cases = [
            (known(), ErrorCode::NoSuchBot),
            (
                SubmitError::ProjectNotFound("no project is titled `x`".to_owned()),
                ErrorCode::ProjectNotFound,
            ),
            (rejected(Rejection::EmptyMessage), ErrorCode::Malformed),
            (
                SubmitError::Engine(EngineError::CommandIdTaken {
                    stream: botd_domain::StreamId::Bot(botd_domain::BotId::from_u128(1)),
                }),
                ErrorCode::CommandIdTaken,
            ),
            (
                rejected(Rejection::TooLong {
                    field: botd_domain::TextField::Title,
                    limit: 120,
                }),
                ErrorCode::Malformed,
            ),
            (
                rejected(Rejection::AlreadyExists),
                ErrorCode::CommandIdTaken,
            ),
            (
                rejected(Rejection::NoStandingThread),
                ErrorCode::Unavailable,
            ),
            (
                SubmitError::Engine(EngineError::Unavailable),
                ErrorCode::Unavailable,
            ),
            (
                SubmitError::Engine(EngineError::ReservedCommandId(CommandId::from_u128(1))),
                ErrorCode::ReservedCommandId,
            ),
        ];
        for (error, code) in cases {
            assert_eq!(failure(&error).0, code, "{error}");
        }
        assert!(failure(&known()).1.contains("chief"));
    }

    fn rejected(rejection: Rejection) -> SubmitError {
        SubmitError::Rejected {
            what: Handed::Task,
            rejection,
        }
    }

    #[test]
    fn an_empty_message_says_what_was_empty() {
        let thought = SubmitError::Rejected {
            what: Handed::Thought,
            rejection: Rejection::EmptyMessage,
        };
        assert_eq!(failure(&thought).1, "the thought is empty");
        assert_eq!(
            failure(&rejected(Rejection::EmptyMessage)).1,
            "the prompt is empty"
        );
    }
}
