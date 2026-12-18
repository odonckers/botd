//! The ACP messages the adapter reads and writes, as hand-written serde
//! types. Every field is optional unless the adapter cannot go on without
//! it, so an agent that sends more, or less than a newer protocol asks, is
//! still understood.

use std::path::Path;

use serde::Deserialize;
use serde_json::{Value, json};

/// The protocol version botd speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// The JSON-RPC error code ACP agents use for "sign in first".
pub const AUTH_REQUIRED: i64 = -32000;

/// The JSON-RPC error code of a method the receiver does not have.
pub const METHOD_NOT_FOUND: i64 = -32601;

/// The `initialize` request. botd advertises no client capability: it has no
/// file system or terminal methods, so an agent uses its own.
pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "clientCapabilities": {},
        "clientInfo": {
            "name": "botd",
            "title": "botd",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

/// A JSON-RPC error object.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
pub struct RpcError {
    pub code: i64,
    #[serde(default)]
    pub message: String,
}

/// What an agent writes on a line.
#[derive(Debug, Deserialize)]
pub struct Line {
    pub id: Option<Value>,
    pub method: Option<String>,
    #[serde(default)]
    pub params: Value,
    pub result: Option<Value>,
    pub error: Option<RpcError>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Initialized {
    pub protocol_version: u32,
    pub agent_capabilities: AgentCapabilities,
    pub agent_info: AgentInfo,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentCapabilities {
    pub load_session: bool,
    pub session_capabilities: SessionCapabilities,
    pub mcp_capabilities: McpCapabilities,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct McpCapabilities {
    pub http: bool,
}

/// Each member is present, as an object, when the agent has the method.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SessionCapabilities {
    pub resume: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AgentInfo {
    pub version: String,
}

/// What `session/new`, `session/load` and `session/resume` answer.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Opened {
    pub session_id: Option<String>,
    pub modes: Option<ModeState>,
    pub config_options: Vec<ConfigOption>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeState {
    pub current_mode_id: String,
    #[serde(default)]
    pub available_modes: Vec<Mode>,
}

#[derive(Debug, Deserialize)]
pub struct Mode {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOption {
    pub id: String,
    pub category: Option<String>,
    pub current_value: Option<Value>,
}

impl Opened {
    /// The ids of the modes the session offers.
    pub fn mode_ids(&self) -> Vec<&str> {
        self.modes
            .iter()
            .flat_map(|m| &m.available_modes)
            .map(|m| m.id.as_str())
            .collect()
    }

    /// The option labelled `category`, or the unlabelled one with id
    /// `fallback`.
    pub fn option(&self, category: &str, fallback: Option<&str>) -> Option<&ConfigOption> {
        self.config_options
            .iter()
            .find(|o| o.category.as_deref() == Some(category))
            .or_else(|| {
                let fallback = fallback?;
                self.config_options
                    .iter()
                    .find(|o| o.category.is_none() && o.id == fallback)
            })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResult {
    pub stop_reason: String,
    #[serde(default)]
    pub usage: Option<PromptUsage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_field_names, reason = "the names ACP gives them")]
pub struct PromptUsage {
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    #[serde(default)]
    pub cached_read_tokens: u64,
    #[serde(default)]
    pub cached_write_tokens: u64,
}

/// A `session/update` notification's parameters.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    pub session_id: String,
    pub update: Update,
}

#[derive(Debug, Deserialize)]
#[allow(clippy::enum_variant_names, reason = "the names ACP gives them")]
#[serde(
    tag = "sessionUpdate",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Update {
    AgentMessageChunk {
        content: Content,
    },
    AgentThoughtChunk {
        content: Content,
    },
    ToolCall(ToolFields),
    ToolCallUpdate(ToolFields),
    Plan {
        #[serde(default)]
        entries: Vec<PlanEntry>,
    },
    CurrentModeUpdate {
        current_mode_id: String,
    },
    /// The user's own message replayed by `session/load`, the agent's
    /// commands, usage and everything a newer protocol adds.
    #[serde(other)]
    Other,
}

/// A content block. Only text is read.
#[derive(Debug, Default, Deserialize)]
pub struct Content {
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolFields {
    pub tool_call_id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub content: Option<Vec<ToolContent>>,
    pub locations: Vec<Location>,
    pub raw_input: Option<Value>,
    pub raw_output: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct Location {
    pub path: String,
}

/// One entry of a tool call's content: a text block, or a diff of a file.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolContent {
    #[serde(rename = "type")]
    pub kind: String,
    pub content: Option<Content>,
    pub path: Option<String>,
    pub old_text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PlanEntry {
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub status: String,
}

/// A `session/request_permission` request's parameters.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    pub tool_call: ToolFields,
    pub options: Vec<PermissionOption>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    #[serde(default)]
    pub kind: Option<String>,
}

/// The parameters of the requests botd makes, so each shape is written once.
pub fn new_session(cwd: &Path, servers: &[Value]) -> Value {
    json!({"cwd": cwd, "mcpServers": servers})
}

pub fn existing_session(native: &str, cwd: &Path, servers: &[Value]) -> Value {
    json!({"sessionId": native, "cwd": cwd, "mcpServers": servers})
}

/// The name the agent knows botd's tool endpoint by.
const TOOL_SERVER: &str = "botd";

/// botd's tool endpoint as an HTTP MCP server. It goes to the agent on its
/// standard input, inside a request, so the token is on no command line.
pub fn tool_server(url: &str, token: &str) -> Value {
    json!({
        "type": "http",
        "name": TOOL_SERVER,
        "url": url,
        "headers": [{"name": "Authorization", "value": format!("Bearer {token}")}],
    })
}

/// A prompt: the words, with `intro` ahead of them as a block of its own
/// when the agent has not yet been given the skills botd hands it.
pub fn prompt(native: &str, intro: Option<&str>, text: &str) -> Value {
    let blocks: Vec<Value> = intro
        .into_iter()
        .chain([text])
        .map(|text| json!({"type": "text", "text": text}))
        .collect();
    json!({"sessionId": native, "prompt": blocks})
}

pub fn set_mode(native: &str, mode: &str) -> Value {
    json!({"sessionId": native, "modeId": mode})
}

pub fn set_config_option(native: &str, option: &str, value: &str) -> Value {
    json!({"sessionId": native, "configId": option, "value": value})
}

/// The answer to a permission request: an option the user chose, or none
/// when the turn was cancelled.
pub fn permission_outcome(option: Option<&str>) -> Value {
    match option {
        Some(id) => json!({"outcome": {"outcome": "selected", "optionId": id}}),
        None => json!({"outcome": {"outcome": "cancelled"}}),
    }
}
