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
                tracing::info!(conn, %command, "guest answer requested");
                return ServerFrame::Response(ResponseFrame {
                    id,
                    body: ResponseBody::ProposalAnswer {
                        command,
                        bot,
                        answer: botd_protocol::ReleasedText(answer),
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

/// Backpressure can outlive the grant that allowed this response into the queue.
pub(super) fn recheck(
    frame: &mut ServerFrame,
    devices: &crate::devices::Devices,
    conn: ConnId,
    eligible: impl FnOnce(botd_domain::BotId) -> bool,
) {
    let ServerFrame::Response(ResponseFrame {
        id,
        body:
            ResponseBody::ProposalAnswer {
                command,
                bot,
                answer,
            },
    }) = frame
    else {
        return;
    };
    if eligible(*bot)
        && devices
            .guest_answer(conn, *command, *bot)
            .is_ok_and(|current| current == answer.0)
    {
        tracing::info!(conn, %command, "guest answer authorized for write");
    } else {
        tracing::warn!(conn, %command, "queued guest answer refused");
        *frame = error(*id, ErrorCode::Forbidden, "answer unavailable".into());
    }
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

    use crate::devices::{Caller, Devices, Listening};
    use crate::hub::Outbox;
    use botd_domain::{Address, DaemonName, Timestamp};
    use botd_protocol::pairing::{self, Fingerprint, Side};
    use botd_protocol::{
        CallId, ClientHello, DeviceRole, ErrorCode, PairRequest, ResponseBody, ResponseFrame,
        ServerFrame,
    };

    const PERSON: &str = "12345678-1234-7234-abcd-123456789011";
    const BOT: BotId = BotId::from_u128(0x12345678_1234_7234_abcd_123456789012);
    const COMMAND: CommandId = CommandId::from_u128(0x12345678_1234_7234_abcd_123456789013);

    fn released(root: &std::path::Path) -> Devices {
        let registry = Devices::open(
            root.join("server/devices.json"),
            Address::new("owner", &DaemonName::tidied("nas")).unwrap(),
            "nas".into(),
            DeviceRole::Operator,
        )
        .unwrap();
        let fingerprint = Fingerprint::of(b"cert");
        registry.listen(Listening {
            fingerprint,
            addresses: vec!["127.0.0.1:7443".into()],
        });
        let invite = registry
            .create_guest_code(PERSON.into(), vec![BOT], Timestamp(i64::MAX), None)
            .unwrap();
        let code = pairing::normalize_code(&invite.code).unwrap();
        let hello = ClientHello {
            protocol: botd_protocol::PROTOCOL_VERSION,
            client: "test".into(),
            token: None,
            pair: Some(PairRequest {
                proof: pairing::proof(&code, &fingerprint, Side::Client),
                name: Some("visitor".into()),
            }),
        };
        let peer = Caller {
            from: "100.64.0.2".parse().unwrap(),
            conn: 7,
            close: std::sync::Arc::new(tokio::sync::Notify::new()),
        };
        let guest = registry.authenticate(&hello, &fingerprint, peer).unwrap();
        registry
            .grant_proposal(COMMAND, guest.device, PERSON.into(), BOT)
            .unwrap();
        registry.propose(7, COMMAND, BOT, "prompt".into()).unwrap();
        let slot = registry.read_proposal(COMMAND).unwrap();
        let claim = registry.claim_text(&slot, "worker").unwrap();
        let completed = registry.finish_text(&claim, Some("answer".into())).unwrap();
        registry.release_text(&completed).unwrap();
        registry
    }

    #[tokio::test]
    async fn queued_answers_require_current_authority_and_exact_content() {
        let dir = tempfile::tempdir().unwrap();
        let devices = released(dir.path());
        let frame = |text: &str| {
            ServerFrame::Response(ResponseFrame {
                id: CallId(3),
                body: ResponseBody::ProposalAnswer {
                    command: COMMAND,
                    bot: BOT,
                    answer: botd_protocol::ReleasedText(text.into()),
                },
            })
        };
        let denied = super::error(CallId(3), ErrorCode::Forbidden, "answer unavailable".into());
        let (outbox, mut inbox) = Outbox::new(false);
        outbox
            .send(frame(&devices.guest_answer(7, COMMAND, BOT).unwrap()))
            .await;
        for (conn, eligible, text, expected) in [
            (7, true, "answer", frame("answer")),
            (8, true, "answer", denied.clone()),
            (7, false, "answer", denied.clone()),
            (7, true, "changed", denied.clone()),
        ] {
            let mut response = frame(text);
            super::recheck(&mut response, &devices, conn, |id| eligible && id == BOT);
            assert_eq!(response, expected);
        }
        devices.revoke_proposal(COMMAND).unwrap();
        let mut queued = inbox.frames.recv().await.unwrap();
        super::recheck(&mut queued, &devices, 7, |_| true);
        assert_eq!(queued, denied);
        let mut heartbeat = ServerFrame::Heartbeat;
        super::recheck(&mut heartbeat, &devices, 7, |_| panic!());
        assert_eq!(heartbeat, ServerFrame::Heartbeat);
    }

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
