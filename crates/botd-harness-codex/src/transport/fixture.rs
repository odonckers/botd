//! One private dynamic tool. Only an explicit decision on the original
//! prompt can call the supplied reader. No content is kept between calls.
use super::{HarnessError, Transport, invalid};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, io, sync::Arc};

pub(crate) enum Incoming {
    Frame(String),
    Approval(Prompt),
}

pub(crate) enum Decision {
    Accept,
    Decline,
    Cancel,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    method: String,
    params: Params,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Params {
    thread_id: String,
    turn_id: String,
    call_id: String,
    #[serde(rename = "namespace")]
    _namespace: (),
    tool: String,
    arguments: Arguments,
    supported_result_format: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    path: String,
}

pub(crate) struct Prompt {
    token: Arc<()>,
    request: Request,
}

impl Prompt {
    pub(crate) fn call_id(&self) -> &str {
        &self.request.params.call_id
    }
    pub(crate) fn path(&self) -> &str {
        &self.request.params.arguments.path
    }
}

#[derive(Default)]
pub(super) struct Calls {
    pending: Option<Arc<()>>,
    ids: HashSet<u64>,
    seen: HashSet<String>,
}

fn valid_id(id: &str) -> bool {
    id.len() <= 256 && !id.trim().is_empty() && !id.chars().any(char::is_control)
}

impl Calls {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn begin(
        &mut self,
        line: &str,
        thread: &str,
        turn: &str,
    ) -> Result<Incoming, HarnessError> {
        // Struct decoding can also accept positional arrays.
        let wire: Value = serde_json::from_str(line).map_err(|_| invalid())?;
        if !wire["params"]["arguments"].is_object() {
            return Err(invalid());
        }
        let request: Request = serde_json::from_str(line).map_err(|_| invalid())?;
        let p = &request.params;
        if request.method != "item/tool/call"
            || p.thread_id != thread
            || p.turn_id != turn
            || ![thread, turn, &p.call_id].into_iter().all(valid_id)
            || p.tool != "botd_read"
            || p.arguments.path != "sample"
            || p.supported_result_format != "structuredContent"
            || self.ids.len() >= 1024
            || !self.ids.insert(request.id)
            || !self.seen.insert(p.call_id.clone())
        {
            return Err(invalid());
        }
        let token = Arc::new(());
        self.pending = Some(token.clone());
        Ok(Incoming::Approval(Prompt { token, request }))
    }
}

impl Transport {
    pub(crate) async fn receive_fixture(
        &mut self,
        thread: &str,
        turn: &str,
    ) -> Result<Incoming, HarnessError> {
        self.next(super::Mode::Fixture(thread, turn)).await
    }
}

impl Calls {
    pub(super) fn resolve(
        &mut self,
        prompt: &Prompt,
        decision: &Decision,
        read: impl FnOnce(&str) -> io::Result<String>,
    ) -> Result<String, HarnessError> {
        let token = self.pending.take().ok_or_else(invalid)?;
        if !Arc::ptr_eq(&token, &prompt.token) {
            return Err(invalid());
        }
        let (success, text) = match decision {
            Decision::Accept => match read(prompt.path()) {
                Ok(text) if text.len() <= 4096 => (true, text),
                _ => (false, "read failed".into()),
            },
            Decision::Decline | Decision::Cancel => (false, "denied".into()),
        };
        let frame = json!({"id":prompt.request.id,"result":{"success":success,"contentItems":[{"type":"inputText","text":text}]}});
        Ok(frame.to_string())
    }
}
