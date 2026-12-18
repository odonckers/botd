//! A minimal MCP client over streamable HTTP, for botd's own tool endpoint:
//! `initialize`, `tools/list` and `tools/call`, nothing else. The bearer
//! token goes in a header and is never logged.

use botd_provider::ToolEndpoint;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};

const PROTOCOL_VERSION: &str = "2025-06-18";
/// What the model sees before the endpoint's own tool names.
pub const PREFIX: &str = "botd__";

/// A tool the endpoint offers.
#[derive(Clone, PartialEq, Debug)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub schema: Value,
}

pub struct Mcp {
    client: reqwest::Client,
    url: String,
    token: String,
    session: Option<String>,
    next_id: u64,
}

impl Mcp {
    /// Connects and lists the tools.
    pub async fn connect(
        client: reqwest::Client,
        endpoint: &ToolEndpoint,
    ) -> Result<(Self, Vec<McpTool>), String> {
        let mut mcp = Self {
            client,
            url: endpoint.url.clone(),
            token: endpoint.token.clone(),
            session: None,
            next_id: 1,
        };
        mcp.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "botd", "version": env!("CARGO_PKG_VERSION")},
            }),
        )
        .await?;
        mcp.notify("notifications/initialized").await?;
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = cursor
                .as_ref()
                .map_or_else(|| json!({}), |c| json!({"cursor": c}));
            let page = mcp.request("tools/list", params).await?;
            for tool in page
                .get("tools")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(name) = tool.get("name").and_then(Value::as_str) else {
                    continue;
                };
                tools.push(McpTool {
                    name: name.to_owned(),
                    description: tool
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    schema: tool
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                });
            }
            cursor = page
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok((mcp, tools))
    }

    /// Calls a tool. The text the tool answered, and whether it is an error.
    pub async fn call(&mut self, name: &str, arguments: Value) -> Result<(String, bool), String> {
        let result = self
            .request("tools/call", json!({"name": name, "arguments": arguments}))
            .await?;
        let text: Vec<String> = result
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|part| match part.get("text").and_then(Value::as_str) {
                Some(t) => t.to_owned(),
                None => part.to_string(),
            })
            .collect();
        let is_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok((text.join("\n"), is_error))
    }

    async fn post(&mut self, body: &Value) -> Result<reqwest::Response, String> {
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", self.token))
            .map_err(|_| "the tool endpoint's token is not a header value".to_owned())?;
        auth.set_sensitive(true);
        let mut request = self
            .client
            .post(&self.url)
            .header(AUTHORIZATION, auth)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", PROTOCOL_VERSION)
            .json(body);
        if let Some(session) = &self.session {
            request = request.header("Mcp-Session-Id", session);
        }
        let response = request
            .send()
            .await
            .map_err(|e| format!("botd's tool endpoint did not answer: {e}"))?;
        if let Some(id) = response
            .headers()
            .get("Mcp-Session-Id")
            .and_then(|v| v.to_str().ok())
        {
            self.session = Some(id.to_owned());
        }
        if !response.status().is_success() {
            return Err(format!(
                "botd's tool endpoint answered {}",
                response.status()
            ));
        }
        Ok(response)
    }

    async fn notify(&mut self, method: &str) -> Result<(), String> {
        self.post(&json!({"jsonrpc": "2.0", "method": method}))
            .await
            .map(drop)
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let response = self
            .post(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        let event_stream = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.starts_with("text/event-stream"));
        let text = response
            .text()
            .await
            .map_err(|e| format!("botd's tool endpoint did not answer: {e}"))?;
        let message = if event_stream {
            text.split("\n\n")
                .filter_map(|event| {
                    let data: Vec<&str> = event
                        .lines()
                        .filter_map(|l| l.strip_prefix("data:"))
                        .map(str::trim_start)
                        .collect();
                    serde_json::from_str::<Value>(&data.join("\n")).ok()
                })
                .find(|m| m.get("id") == Some(&json!(id)))
        } else {
            serde_json::from_str::<Value>(&text).ok()
        }
        .ok_or_else(|| format!("botd's tool endpoint gave no answer to {method}"))?;
        if let Some(error) = message.get("error") {
            let why = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("an error");
            return Err(format!("{method}: {why}"));
        }
        Ok(message.get("result").cloned().unwrap_or(Value::Null))
    }
}
