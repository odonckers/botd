//! Local account status only. This neither validates credentials nor authorizes a turn.
use botd_harness::HarnessError;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Status {
    SignedOut,
    ChatGpt,
    ApiKey,
    NotRequired,
    Unsupported,
}

pub(crate) fn request(id: i64) -> Value {
    json!({"id":id,"method":"account/read","params":{"refreshToken":false}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    id: i64,
    result: AccountRead,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountRead {
    requires_openai_auth: bool,
    account: Option<Account>,
}

#[derive(Deserialize)]
struct Account {
    #[serde(rename = "type")]
    kind: String,
}

fn invalid() -> HarnessError {
    HarnessError::Failed("invalid Codex account status".into())
}

pub(crate) fn status(frame: &str, expected_id: i64) -> Result<Status, HarnessError> {
    // Reject positional arrays, then decode the original for duplicate-field checks.
    let wire: Value = serde_json::from_str(frame).map_err(|_| invalid())?;
    let account = &wire["result"]["account"];
    if !wire["result"].is_object() || !(account.is_null() || account.is_object()) {
        return Err(invalid());
    }
    let reply: Reply = serde_json::from_str(frame).map_err(|_| invalid())?;
    if reply.id != expected_id {
        return Err(invalid());
    }
    Ok(
        match reply.result.account.as_ref().map(|a| a.kind.as_str()) {
            None if reply.result.requires_openai_auth => Status::SignedOut,
            None => Status::NotRequired,
            Some("chatgpt") if reply.result.requires_openai_auth => Status::ChatGpt,
            Some("apiKey") => Status::ApiKey,
            Some(_) => Status::Unsupported,
        },
    )
}

#[cfg(test)]
mod tests;
