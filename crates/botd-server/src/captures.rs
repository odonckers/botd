//! The requests about what waits on the person: `capture` hands a bot a
//! thought, and `answer_decision` answers a decision an agent raised.

use botd_domain::{
    BotName, CommandId, DecisionAnswer, DecisionId, ProjectSelector, ThreadCommand, ThreadId,
};
use botd_engine::CaptureRequest;
use botd_protocol::{CallId, ErrorCode, ResponseBody, ResponseFrame, ServerFrame};

use crate::connection::{Context, answer, error};
use crate::tasks::{default_bot, failure};

/// Hands a bot a thought. A request that names no bot goes to the server's
/// default bot.
pub(crate) async fn capture(
    context: &Context,
    id: CallId,
    command: CommandId,
    text: String,
    bot: Option<BotName>,
    project: Option<ProjectSelector>,
) -> ServerFrame {
    let named = match bot {
        Some(bot) => bot,
        None => match default_bot(context) {
            Ok(bot) => bot,
            Err(message) => return error(id, ErrorCode::NoDefaultBot, message),
        },
    };
    let request = CaptureRequest {
        bot: named,
        text,
        project,
    };
    match context.engine.capture(command, request).await {
        Ok(captured) => ServerFrame::Response(ResponseFrame {
            id,
            body: ResponseBody::CaptureStored {
                capture: captured.capture,
                bot: captured.bot,
            },
        }),
        Err(e) => {
            let (code, message) = failure(&e, "the thought");
            error(id, code, message)
        }
    }
}

/// Answers a decision of `thread`, as the thread's own command.
pub(crate) async fn answer_decision(
    context: &Context,
    id: CallId,
    thread: ThreadId,
    command: CommandId,
    decision: DecisionId,
    reply: DecisionAnswer,
) -> ServerFrame {
    let command_body = ThreadCommand::AnswerDecision {
        decision,
        answer: reply,
    };
    answer(
        id,
        context.engine.dispatch(thread, command, command_body).await,
    )
}
