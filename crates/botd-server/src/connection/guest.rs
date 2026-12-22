//! Directory-only requests have no reason to access the owner's projections.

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
