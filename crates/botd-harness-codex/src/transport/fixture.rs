//! Private dynamic file tools. Only an explicit decision on the original
//! prompt can call the supplied handler. No content is kept between calls.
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
#[serde(untagged, deny_unknown_fields)]
enum Arguments {
    Read {
        path: String,
    },
    #[cfg(feature = "local-codex")]
    Write {
        path: String,
        content: String,
    },
}

impl Arguments {
    fn path(&self) -> &str {
        match self {
            Self::Read { path } => path,
            #[cfg(feature = "local-codex")]
            Self::Write { path, .. } => path,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FilePolicy {
    Sample,
    #[cfg(feature = "local-codex")]
    Source,
    #[cfg(feature = "local-codex")]
    Create,
    #[cfg(feature = "local-codex")]
    Edit,
    #[cfg(feature = "local-codex")]
    Check,
}

impl FilePolicy {
    pub(crate) fn limit(self) -> usize {
        match self {
            Self::Sample => 4096,
            #[cfg(feature = "local-codex")]
            Self::Source | Self::Create | Self::Edit | Self::Check => 32 * 1024,
        }
    }

    fn permits(self, p: &Params) -> bool {
        let path = p.arguments.path();
        match (&p.arguments, p.tool.as_str()) {
            (Arguments::Read { .. }, "botd_read") => {}
            #[cfg(feature = "local-codex")]
            (Arguments::Write { content, .. }, "botd_create")
                if matches!(self, Self::Create) && content.len() <= 4096 => {}
            #[cfg(feature = "local-codex")]
            (Arguments::Write { content, .. }, "botd_edit")
                if matches!(self, Self::Edit | Self::Check) && content.len() <= 4096 => {}
            #[cfg(feature = "local-codex")]
            (Arguments::Read { .. }, "botd_check")
                if matches!(self, Self::Check)
                    && std::path::Path::new(path)
                        .extension()
                        .is_some_and(|ext| ext == "sh") => {}
            _ => return false,
        }
        match self {
            Self::Sample => path == "sample",
            #[cfg(feature = "local-codex")]
            Self::Source | Self::Create | Self::Edit | Self::Check => {
                !path.is_empty() && path.len() <= 128 && !path.chars().any(char::is_control)
            }
        }
    }
}

pub(crate) struct Prompt {
    policy: FilePolicy,
    token: Arc<()>,
    request: Request,
}

impl Prompt {
    pub(crate) fn call_id(&self) -> &str {
        &self.request.params.call_id
    }
    pub(crate) fn path(&self) -> &str {
        self.request.params.arguments.path()
    }

    pub(crate) fn tool(&self) -> &str {
        &self.request.params.tool
    }
    pub(crate) fn is_check(&self) -> bool {
        self.tool() == "botd_check"
    }

    pub(crate) fn is_edit(&self) -> bool {
        self.request.params.tool == "botd_edit"
    }

    pub(crate) fn content(&self) -> Option<&str> {
        match &self.request.params.arguments {
            Arguments::Read { .. } => None,
            #[cfg(feature = "local-codex")]
            Arguments::Write { content, .. } => Some(content),
        }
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
        policy: FilePolicy,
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
            || !policy.permits(p)
            || p.supported_result_format != "structuredContent"
            || self.ids.len() >= 1024
            || !self.ids.insert(request.id)
            || !self.seen.insert(p.call_id.clone())
        {
            return Err(invalid());
        }
        let token = Arc::new(());
        self.pending = Some(token.clone());
        Ok(Incoming::Approval(Prompt {
            policy,
            token,
            request,
        }))
    }
}

impl Transport {
    pub(crate) async fn receive_file(
        &mut self,
        thread: &str,
        turn: &str,
        policy: FilePolicy,
    ) -> Result<Incoming, HarnessError> {
        self.next(super::Mode::File(thread, turn, policy)).await
    }
}

impl Calls {
    pub(super) async fn resolve<F: Future<Output = io::Result<String>>>(
        &mut self,
        prompt: &Prompt,
        decision: &Decision,
        perform: impl FnOnce() -> F,
    ) -> Result<String, HarnessError> {
        let token = self.pending.take().ok_or_else(invalid)?;
        if !Arc::ptr_eq(&token, &prompt.token) {
            return Err(invalid());
        }
        let (success, text) = match decision {
            Decision::Accept => match perform().await {
                Ok(text) if text.len() <= prompt.policy.limit() => (true, text),
                _ if prompt.is_check() => (false, "check failed".into()),
                _ if prompt.is_edit() => (false, "edit failed".into()),
                _ if prompt.content().is_some() => (false, "create failed".into()),
                _ => (false, "read failed".into()),
            },
            Decision::Decline | Decision::Cancel => (false, "denied".into()),
        };
        let frame = json!({"id":prompt.request.id,"result":{"success":success,"contentItems":[{"type":"inputText","text":text}]}});
        Ok(frame.to_string())
    }
}
