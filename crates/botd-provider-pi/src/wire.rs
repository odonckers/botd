//! The pi RPC records the adapter reads and writes, as hand-written serde
//! types. Every field is optional unless the adapter cannot go on without
//! it, so a pi that sends more is still understood. A record whose `type` the
//! adapter does not know is [`Frame::Other`].

use serde::Deserialize;
use serde_json::{Value, json};

/// What pi writes on one line of its output.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Frame {
    Response(Response),
    AgentSettled {
        #[serde(default)]
        aborted: bool,
    },
    MessageStart {
        message: Message,
    },
    MessageUpdate {
        assistant_message_event: StreamEvent,
    },
    MessageEnd {
        message: Message,
    },
    ToolExecutionStart {
        tool_call_id: String,
        tool_name: String,
        #[serde(default)]
        args: Value,
    },
    ToolExecutionUpdate {
        tool_call_id: String,
        #[serde(default)]
        partial_result: Value,
    },
    ToolExecutionEnd {
        tool_call_id: String,
        #[serde(default)]
        result: Value,
        #[serde(default)]
        is_error: bool,
    },
    /// A dialog or a notification an extension asks the client to show.
    ExtensionUiRequest {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        method: String,
    },
    #[serde(other)]
    Other,
}

/// The answer to a command. A command's response repeats its `id`; the one
/// pi writes for a line it cannot parse has none.
#[derive(Debug, Deserialize)]
pub struct Response {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub success: bool,
    #[serde(default)]
    pub data: Value,
    /// Usually a string, but whatever pi sent is kept, so a response with
    /// another kind of `error` still settles its call.
    #[serde(default)]
    pub error: Value,
}

impl Response {
    /// What the failure says, or a plain statement when it says nothing.
    pub fn error_text(&self) -> String {
        match &self.error {
            Value::Null => "the command failed".to_owned(),
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }
}

/// A message of the conversation, as `message_start` and `message_end` carry
/// it. Only an assistant message's end and its content matter to botd.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Message {
    pub role: String,
    pub content: Value,
    pub stop_reason: Option<String>,
    #[serde(rename = "errorMessage")]
    pub error: Option<String>,
    pub usage: Option<Usage>,
}

/// pi's token counts. `input` leaves out what the cache supplied, and
/// `output` includes the reasoning.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// The delta-only stream records of one assistant message.
#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum StreamEvent {
    TextDelta {
        content_index: u64,
        #[serde(default)]
        delta: String,
    },
    ThinkingDelta {
        content_index: u64,
        #[serde(default)]
        delta: String,
    },
    #[serde(other)]
    Other,
}

/// A block of an assistant message's content.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Block {
    Text {
        #[serde(default)]
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    #[serde(other)]
    Other,
}

impl Message {
    /// The content blocks of an assistant message, in order.
    pub fn blocks(&self) -> Vec<Block> {
        match &self.content {
            Value::Array(blocks) => blocks
                .iter()
                .map(|b| serde_json::from_value(b.clone()).unwrap_or(Block::Other))
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// The text of a tool result's content blocks.
pub fn result_text(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| b.get("text")?.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// One model of `get_available_models`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub provider: String,
}

impl Model {
    /// How botd names the model: pi's provider and id.
    pub fn name(&self) -> String {
        format!("{}/{}", self.provider, self.id)
    }
}

/// The thinking levels pi accepts.
pub const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

// Commands. `Transport` adds the `id`.

pub fn command(kind: &str) -> Value {
    json!({"type": kind})
}

pub fn prompt(message: &str) -> Value {
    json!({"type": "prompt", "message": message})
}

pub fn steer(message: &str) -> Value {
    json!({"type": "steer", "message": message})
}

pub fn set_model(model: &Model) -> Value {
    json!({"type": "set_model", "provider": model.provider, "modelId": model.id})
}

pub fn set_thinking_level(level: &str) -> Value {
    json!({"type": "set_thinking_level", "level": level})
}

pub fn switch_session(path: &std::path::Path) -> Value {
    json!({"type": "switch_session", "sessionPath": path})
}

/// The reply that dismisses an extension's dialog. botd shows pi's extensions
/// no dialog, and a dismissed dialog is no one's approval.
pub fn dismiss_dialog(id: &str) -> Value {
    json!({"type": "extension_ui_response", "id": id, "cancelled": true})
}

/// The dialog methods of an extension, which wait for the client.
pub fn is_dialog(method: &str) -> bool {
    matches!(method, "select" | "confirm" | "input" | "editor")
}
