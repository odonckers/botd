//! The request that hands a bot a thought: `capture`. The person answers a
//! decision an agent raised with `thread_command`, as for any thread.

use botd_domain::{BotName, CommandId, ProjectSelector};
use botd_engine::CaptureRequest;
use botd_protocol::{CallId, ErrorCode, ResponseBody, ResponseFrame, ServerFrame};

use crate::connection::{Context, error};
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
    match context
        .engine
        .capture(command, context.origin(), request)
        .await
    {
        Ok(captured) => ServerFrame::Response(ResponseFrame {
            id,
            body: ResponseBody::CaptureStored {
                capture: captured.capture,
                bot: captured.bot,
            },
        }),
        Err(e) => {
            let (code, message) = failure(&e);
            error(id, code, message)
        }
    }
}
