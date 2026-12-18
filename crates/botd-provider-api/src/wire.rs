//! The chat completions wire format, as Mistral and OpenAI-compatible
//! servers speak it: the request botd sends, and the streamed reply read
//! back into one [`Reply`].

use botd_provider::domain::Usage;
use serde_json::{Value, json};

use crate::Api;
use crate::conversation::{Message, ToolCall};

/// A tool the model may call.
#[derive(Clone, PartialEq, Debug)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    /// A JSON Schema for the arguments.
    pub parameters: Value,
}

/// The body of a chat completions request.
pub fn request_body(
    api: Api,
    model: &str,
    system: &str,
    messages: &[Message],
    tools: &[ToolDef],
    stream: bool,
) -> Value {
    let mut wire = vec![json!({"role": "system", "content": system})];
    for message in messages {
        wire.push(match message {
            Message::User { text } => json!({"role": "user", "content": text}),
            Message::Assistant {
                text, tool_calls, ..
            } => {
                let mut m = json!({"role": "assistant", "content": text});
                if !tool_calls.is_empty() {
                    m["tool_calls"] = tool_calls
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.id,
                                "type": "function",
                                "function": {"name": c.name, "arguments": c.arguments},
                            })
                        })
                        .collect();
                }
                m
            }
            Message::Tool {
                call_id,
                name,
                content,
                ..
            } => json!({
                "role": "tool",
                "tool_call_id": call_id,
                "name": name,
                "content": content,
            }),
        });
    }
    let mut body = json!({"model": model, "messages": wire, "stream": stream});
    if !tools.is_empty() {
        body["tools"] = tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    },
                })
            })
            .collect();
        body["tool_choice"] = json!("auto");
    }
    if stream && api == Api::Openai {
        body["stream_options"] = json!({"include_usage": true});
    }
    body
}

/// A piece of the reply as it arrives, to show while the model writes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Piece {
    Text(String),
    Reasoning(String),
}

/// The whole reply of one model call.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Reply {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Option<Usage>,
    /// The server said the reply was an error, as a streamed event.
    pub error: Option<String>,
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

/// Reads a server-sent event stream a chunk at a time.
#[derive(Default)]
pub struct Accumulator {
    buffer: Vec<u8>,
    data: Vec<String>,
    reply: Reply,
    calls: Vec<(u64, PartialCall)>,
    done: bool,
}

impl Accumulator {
    /// Takes the next bytes of the stream and returns what they show.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Piece> {
        self.buffer.extend_from_slice(bytes);
        let mut pieces = Vec::new();
        while let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
            let raw: Vec<u8> = self.buffer.drain(..=end).collect();
            let line = String::from_utf8_lossy(&raw);
            let line = line.trim_end_matches(['\n', '\r']);
            if line.is_empty() {
                let event = self.data.join("\n");
                self.data.clear();
                if !event.is_empty() {
                    self.event(&event, &mut pieces);
                }
            } else if let Some(rest) = line.strip_prefix("data:") {
                self.data
                    .push(rest.strip_prefix(' ').unwrap_or(rest).to_owned());
            }
        }
        pieces
    }

    fn event(&mut self, event: &str, pieces: &mut Vec<Piece>) {
        if event.trim() == "[DONE]" {
            self.done = true;
            return;
        }
        let Ok(chunk) = serde_json::from_str::<Value>(event) else {
            return;
        };
        if let Some(error) = chunk.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| error.as_str())
                .unwrap_or("the server reported an error");
            self.reply.error = Some(message.to_owned());
            return;
        }
        if let Some(usage) = chunk.get("usage").filter(|u| u.is_object()) {
            self.reply.usage = Some(usage_of(usage));
        }
        let Some(choice) = chunk.get("choices").and_then(|c| c.get(0)) else {
            return;
        };
        let delta = choice.get("delta").unwrap_or(&Value::Null);
        let text = text_of(delta.get("content"));
        if !text.is_empty() {
            self.reply.text.push_str(&text);
            pieces.push(Piece::Text(text));
        }
        let thinking = ["reasoning_content", "reasoning"]
            .iter()
            .find_map(|k| delta.get(*k).and_then(Value::as_str))
            .map(str::to_owned)
            .or_else(|| thinking_of(delta.get("content")))
            .unwrap_or_default();
        if !thinking.is_empty() {
            self.reply.reasoning.push_str(&thinking);
            pieces.push(Piece::Reasoning(thinking));
        }
        for call in delta
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let index = call.get("index").and_then(Value::as_u64).unwrap_or(0);
            let at = if let Some(at) = self.calls.iter().position(|(i, _)| *i == index) {
                at
            } else {
                self.calls.push((index, PartialCall::default()));
                self.calls.len() - 1
            };
            let partial = &mut self.calls[at].1;
            if let Some(id) = call.get("id").and_then(Value::as_str)
                && !id.is_empty()
            {
                id.clone_into(&mut partial.id);
            }
            let function = call.get("function").unwrap_or(&Value::Null);
            if let Some(name) = function.get("name").and_then(Value::as_str) {
                partial.name.push_str(name);
            }
            match function.get("arguments") {
                Some(Value::String(s)) => partial.arguments.push_str(s),
                Some(v) if v.is_object() => partial.arguments = v.to_string(),
                _ => {}
            }
        }
    }

    /// The reply, once the stream has ended. A call the server left no id
    /// on gets one, nine letters and digits, which Mistral's API also takes.
    pub fn finish(mut self) -> Reply {
        let mut calls = std::mem::take(&mut self.calls);
        calls.sort_by_key(|(i, _)| *i);
        self.reply.tool_calls = calls
            .into_iter()
            .filter(|(_, c)| !c.name.is_empty())
            .map(|(_, c)| ToolCall {
                id: if c.id.is_empty() {
                    fresh_call_id()
                } else {
                    c.id
                },
                name: c.name,
                arguments: if c.arguments.trim().is_empty() {
                    "{}".to_owned()
                } else {
                    c.arguments
                },
            })
            .collect();
        self.reply
    }

    /// Whether the server sent its end marker.
    pub fn is_done(&self) -> bool {
        self.done
    }
}

fn fresh_call_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..9].to_owned()
}

/// The text of a `content` field: a string, or Mistral's list of parts.
fn text_of(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect(),
        _ => String::new(),
    }
}

/// The reasoning in Mistral's list of `thinking` parts.
fn thinking_of(content: Option<&Value>) -> Option<String> {
    let parts = content?.as_array()?;
    let text: String = parts
        .iter()
        .filter(|p| p.get("type").and_then(Value::as_str) == Some("thinking"))
        .flat_map(|p| {
            p.get("thinking")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .collect();
    (!text.is_empty()).then_some(text)
}

/// Token counts as the reply reports them. Cached tokens are part of the
/// input, as `botd_provider::domain::Usage` has them.
pub fn usage_of(usage: &Value) -> Usage {
    let n = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
    Usage {
        input_tokens: n(usage.get("prompt_tokens")),
        cache_read_tokens: n(usage
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))),
        cache_write_tokens: 0,
        output_tokens: n(usage.get("completion_tokens")),
    }
}

/// The text of a reply that was not streamed.
pub fn text_of_completion(body: &Value) -> Option<String> {
    let message = body.get("choices")?.get(0)?.get("message")?;
    Some(text_of(message.get("content")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&str]) -> (Vec<Piece>, Reply) {
        let mut acc = Accumulator::default();
        let mut pieces = Vec::new();
        for c in chunks {
            pieces.extend(acc.feed(c.as_bytes()));
        }
        (pieces, acc.finish())
    }

    #[test]
    fn text_arrives_in_pieces_and_usage_in_the_last_chunk() {
        let (pieces, reply) = run(&[
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"con",
            "tent\":\"lo\"}}]}\r\n\r\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2,\"prompt_tokens_details\":{\"cached_tokens\":3}}}\n\ndata: [DONE]\n\n",
        ]);
        assert_eq!(
            pieces,
            [Piece::Text("Hel".into()), Piece::Text("lo".into())]
        );
        assert_eq!(reply.text, "Hello");
        let usage = reply.usage.unwrap();
        assert_eq!(
            (
                usage.input_tokens,
                usage.cache_read_tokens,
                usage.output_tokens
            ),
            (7, 3, 2)
        );
    }

    #[test]
    fn a_tool_call_split_across_chunks_is_joined_by_its_index() {
        let (_, reply) = run(&[
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"abc123def\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"pa\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"th\\\":\\\"a\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"name\":\"ls\"}}]}}]}\n\n",
        ]);
        assert_eq!(reply.tool_calls.len(), 2);
        assert_eq!(reply.tool_calls[0].id, "abc123def");
        assert_eq!(reply.tool_calls[0].arguments, "{\"path\":\"a\"}");
        assert_eq!(reply.tool_calls[1].arguments, "{}");
        assert_eq!(reply.tool_calls[1].id.len(), 9);
    }

    #[test]
    fn mistrals_content_parts_and_reasoning_fields_are_read() {
        let (pieces, reply) = run(&[
            "data: {\"choices\":[{\"delta\":{\"content\":[{\"type\":\"thinking\",\"thinking\":[{\"type\":\"text\",\"text\":\"hm\"}]},{\"type\":\"text\",\"text\":\"ok\"}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"so\"}}]}\n\n",
        ]);
        assert_eq!(reply.text, "ok");
        assert_eq!(reply.reasoning, "hmso");
        assert_eq!(pieces.len(), 3);
    }

    #[test]
    fn a_streamed_error_is_kept() {
        let (_, reply) = run(&["data: {\"error\":{\"message\":\"overloaded\"}}\n\n"]);
        assert_eq!(reply.error.as_deref(), Some("overloaded"));
    }

    #[test]
    fn only_openai_is_asked_for_stream_usage() {
        let body = |api| request_body(api, "m", "s", &[], &[], true);
        assert!(body(Api::Openai).get("stream_options").is_some());
        assert!(body(Api::Mistral).get("stream_options").is_none());
    }
}
