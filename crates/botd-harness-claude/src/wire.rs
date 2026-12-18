//! The CLI's stream-json protocol: one JSON object per line each way.
//!
//! Only the fields the adapter reads are named. Unknown line types, block
//! types and stream events parse to an `Other` variant and are skipped, so a
//! CLI that adds a frame does not break the session.

use serde::Deserialize;
use serde_json::{Value, json};

/// One line the CLI writes on stdout.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Line {
    /// Where a user message is: `queued`, `started`, then `completed`, or
    /// `cancelled` before or after it started. The CLI runs one message at
    /// a time, and everything it writes between a message's `started` and
    /// its end belongs to that message.
    CommandLifecycle { command_uuid: String, state: String },
    /// The conversation was replaced, as `/clear` does. Lines from here on
    /// carry the new conversation's `session_id`.
    ConversationReset,
    StreamEvent {
        event: StreamEvent,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
    },
    /// A settled assistant message, usually one content block per line.
    Assistant {
        message: AssistantMessage,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
        /// The CLI's own report of a failed API call, worded as a reply.
        #[serde(default)]
        is_api_error_message: bool,
        /// The failed call's category, as `system/api_retry` names them.
        #[serde(default)]
        error: Option<String>,
    },
    /// Tool results, and the CLI's echo of prompts.
    User {
        message: UserFrame,
        #[serde(default)]
        parent_tool_use_id: Option<String>,
    },
    /// The end of a turn.
    Result(TurnResult),
    /// The CLI asks botd something, such as permission to run a tool.
    ControlRequest { request_id: String, request: Value },
    /// The CLI's answer to a control request botd sent.
    ControlResponse { response: ControlResponse },
    /// The CLI took back a control request it sent.
    ControlCancelRequest { request_id: String },
    /// A note from the CLI about the session, such as a retry.
    System(System),
    #[serde(other)]
    Other,
}

/// The `system` lines the adapter reads, by `subtype`.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "subtype", rename_all = "snake_case")]
pub enum System {
    /// An API request failed and the CLI will retry it.
    ApiRetry {
        /// Present while the retry waits for a usage limit to reset, which
        /// the CLI reports only with `CLAUDE_CODE_RETRY_WATCHDOG` set.
        #[serde(default)]
        usage_limit: Option<UsageLimit>,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
pub struct UsageLimit {
    /// When the limit resets, in Unix seconds.
    #[serde(default)]
    pub resets_at: Option<i64>,
    /// Which limit, such as `five_hour` or `seven_day`.
    #[serde(default)]
    pub rate_limit_type: Option<String>,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct AssistantMessage {
    pub id: String,
    #[serde(default)]
    pub content: Vec<Block>,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct UserFrame {
    /// A string for a prompt, an array of blocks for tool results.
    #[serde(default)]
    pub content: Value,
}

impl UserFrame {
    /// The tool results the frame carries.
    pub fn tool_results(&self) -> Vec<ToolResult> {
        let Value::Array(blocks) = &self.content else {
            return vec![];
        };
        blocks
            .iter()
            .filter_map(|b| serde_json::from_value::<ToolResult>(b.clone()).ok())
            .filter(|r| r.kind == "tool_result")
            .collect()
    }
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct ToolResult {
    #[serde(rename = "type")]
    pub kind: String,
    pub tool_use_id: String,
    /// A string, or an array of content blocks.
    #[serde(default)]
    pub content: Value,
    #[serde(default)]
    pub is_error: bool,
}

impl ToolResult {
    /// The result's text: the string, or its text blocks joined.
    pub fn text(&self) -> String {
        match &self.content {
            Value::String(text) => text.clone(),
            Value::Array(blocks) => blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    #[serde(other)]
    Other,
}

/// The Messages API stream events the CLI passes through with
/// `--include-partial-messages`.
#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    MessageStart {
        message: MessageStart,
    },
    ContentBlockDelta {
        index: usize,
        delta: StreamDelta,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct MessageStart {
    pub id: String,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamDelta {
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        thinking: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct TurnResult {
    pub subtype: String,
    /// The conversation the turn ran in, the id `--resume` takes.
    #[serde(default)]
    pub session_id: Option<String>,
    /// The user messages the turn answered. A turn the CLI started on its
    /// own names none, unless a queued message joined it.
    #[serde(default)]
    pub user_message_uuid: Option<String>,
    #[serde(default)]
    pub user_message_uuids: Vec<String>,
    #[serde(default)]
    pub is_error: bool,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub usage: Option<WireUsage>,
}

impl TurnResult {
    /// Whether the result says which user messages it answered, and if so,
    /// whether `uuid` is one of them.
    pub fn answers(&self, uuid: &str) -> Option<bool> {
        let mut named = self
            .user_message_uuid
            .iter()
            .chain(&self.user_message_uuids)
            .peekable();
        named.peek()?;
        Some(named.any(|u| u == uuid))
    }
}

/// Claude's token counts. The three input counts are disjoint.
#[allow(clippy::struct_field_names, reason = "the CLI's own field names")]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Deserialize)]
pub struct WireUsage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub cache_read_input_tokens: u64,
    #[serde(default)]
    pub cache_creation_input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
#[serde(tag = "subtype", rename_all = "snake_case")]
pub enum ControlResponse {
    Success {
        request_id: String,
        #[serde(default)]
        response: Value,
    },
    Error {
        request_id: String,
        #[serde(default)]
        error: String,
    },
}

/// A `can_use_tool` request: the CLI asks before running a tool.
#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct CanUseTool {
    pub tool_name: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    /// The CLI's own ways to allow it from now on: `addRules`,
    /// `addDirectories`, `setMode` and the like. An answer that picks one
    /// sends it back as `updatedPermissions`.
    #[serde(default)]
    pub permission_suggestions: Vec<Value>,
}

/// A user message, the start of a turn. `uuid` names it in the CLI's
/// `command_lifecycle` lines.
pub fn user_message(uuid: &str, text: &str) -> Value {
    json!({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "text", "text": text}]},
        "parent_tool_use_id": null,
        "session_id": "",
        "uuid": uuid,
    })
}

/// A control request botd sends, such as `initialize` or `interrupt`.
pub fn control_request(request_id: &str, request: &Value) -> Value {
    json!({"type": "control_request", "request_id": request_id, "request": request})
}

/// botd's successful answer to a control request the CLI sent.
pub fn control_success(request_id: &str, response: &Value) -> Value {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response},
    })
}

/// botd's refusal of a control request it does not handle.
pub fn control_error(request_id: &str, error: &str) -> Value {
    json!({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": request_id, "error": error},
    })
}

/// The account part of the `initialize` answer.
#[derive(Clone, PartialEq, Eq, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    #[serde(default)]
    pub token_source: Option<String>,
    #[serde(default)]
    pub api_key_source: Option<String>,
    #[serde(default)]
    pub api_provider: Option<String>,
}

impl Account {
    /// Whether the CLI says it has no credential at all. Only a first-party
    /// account can be judged: Bedrock and Vertex authenticate elsewhere.
    pub fn signed_out(&self) -> bool {
        self.api_provider.as_deref() == Some("firstParty")
            && self.token_source.as_deref() == Some("none")
            && self.api_key_source.is_none()
    }
}

/// The parts of the `initialize` answer the adapter checks.
#[derive(Clone, PartialEq, Eq, Debug, Default, Deserialize)]
pub struct Initialized {
    #[serde(default)]
    pub claude_code_version: Option<String>,
    #[serde(default)]
    pub account: Account,
    /// The slash commands the CLI runs itself when a message starts with
    /// one.
    #[serde(default)]
    pub commands: Vec<Command>,
}

/// One slash command of the `initialize` answer.
#[derive(Clone, PartialEq, Eq, Debug, Default, Deserialize)]
pub struct Command {
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
}
