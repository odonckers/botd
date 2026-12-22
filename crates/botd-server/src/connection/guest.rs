//! Guest directory and proposal requests never consult owner threads or start work.

use super::{
    CallId, ConnId, Context, ErrorCode, RequestBody, ResponseBody, ResponseFrame, ServerFrame,
    error,
};
use botd_protocol::ContactEntry;

pub(super) fn answer(
    context: &Context,
    conn: ConnId,
    id: CallId,
    body: RequestBody,
) -> ServerFrame {
    let denied = || {
        tracing::warn!(conn, "guest directory refused");
        error(id, ErrorCode::Forbidden, "directory unavailable".into())
    };
    let address = match body {
        RequestBody::ReadProposalAnswer { command, bot } => {
            if context.engine.guest_scope(&[bot])
                && let Ok(answer) = context.devices.guest_answer(conn, command, bot)
            {
                tracing::info!(conn, %command, "guest answer delivered");
                return ServerFrame::Response(ResponseFrame {
                    id,
                    body: ResponseBody::ProposalAnswer {
                        command,
                        bot,
                        answer,
                    },
                });
            }
            tracing::warn!(conn, %command, "guest answer refused");
            return error(id, ErrorCode::Forbidden, "answer unavailable".into());
        }
        RequestBody::ProposeTask {
            command,
            bot,
            prompt,
        } => {
            let result = if context.engine.guest_scope(&[bot]) {
                context
                    .devices
                    .propose(conn, command, bot, prompt)
                    .map_err(|(code, _)| code)
            } else {
                Err(ErrorCode::Forbidden)
            };
            if let Err(code) = result {
                tracing::warn!(conn, %command, ?code, "guest proposal refused");
                return error(id, code, "proposal unavailable".into());
            }
            tracing::info!(conn, %command, %bot, "guest proposal received");
            return ServerFrame::Response(ResponseFrame {
                id,
                body: ResponseBody::ProposalReceived { command },
            });
        }
        RequestBody::ListContacts => None,
        RequestBody::ResolveContact { address } => Some(address),
        _ => return denied(),
    };
    let Some(scope) = context.devices.guest_bots(conn) else {
        return denied();
    };
    let entries = if address
        .as_ref()
        .is_some_and(|a| a.daemon_name() != context.engine.identity().daemon())
    {
        Vec::new()
    } else {
        context
            .engine
            .guest_contacts(&scope, address.as_ref().map(botd_domain::Address::name))
            .into_iter()
            .map(|(id, name)| ContactEntry {
                id,
                name,
                avatar: None,
                standing_thread: None,
            })
            .collect()
    };
    if context.devices.guest_bots(conn).as_ref() != Some(&scope) {
        return denied();
    }
    tracing::info!(
        conn,
        exact = address.is_some(),
        returned = entries.len(),
        "guest directory allowed"
    );
    ServerFrame::Response(ResponseFrame {
        id,
        body: ResponseBody::Contacts { entries },
    })
}

pub(super) fn review(context: &Context, id: CallId, body: RequestBody) -> ServerFrame {
    let result = match body {
        RequestBody::GrantProposal {
            command,
            device,
            person,
            bot,
        } if context.engine.guest_scope(&[bot]) => {
            context.devices.grant_proposal(command, device, person, bot)
        }
        RequestBody::ReadProposal { command } => context.devices.read_proposal(command),
        RequestBody::RevokeProposal { command } => context.devices.revoke_proposal(command),
        _ => return error(id, ErrorCode::Forbidden, "proposal unavailable".into()),
    };
    match result {
        Ok(proposal) => ServerFrame::Response(ResponseFrame {
            id,
            body: ResponseBody::Proposal {
                proposal: Box::new(proposal),
            },
        }),
        Err((code, message)) => error(id, code, message),
    }
}

#[cfg(test)]
mod tests {
    use super::super::allowed;
    use botd_domain::{BotId, CommandId, DeviceName};
    use botd_protocol::{RequestBody, Role};

    #[test]
    fn guest_can_offer_work_but_only_an_operator_can_review_it() {
        let command = CommandId::from_u128(1);
        let bot = BotId::from_u128(2);
        let offer = RequestBody::ProposeTask {
            command,
            bot,
            prompt: "test".into(),
        };
        let reviews = [
            RequestBody::GrantProposal {
                command,
                bot,
                device: DeviceName::local(),
                person: String::new(),
            },
            RequestBody::ReadProposal { command },
            RequestBody::RevokeProposal { command },
        ];
        for role in [
            Role::Guest,
            Role::Operator,
            Role::Observer,
            Role::Agent,
            Role::Unknown,
        ] {
            assert_eq!(allowed(role, &offer), role == Role::Guest);
            for review in &reviews {
                assert_eq!(allowed(role, review), role == Role::Operator);
            }
        }
    }
}
