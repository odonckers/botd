//! The chat completions wire format, as Mistral and OpenAI-compatible
//! servers speak it: the request the loop sends, and the streamed reply read
//! back into one [`Reply`].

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

/// Token counts of one model call, or a running total of a turn's.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Usage {
    /// Every input token the model read, cached or not.
    pub input_tokens: u64,
    /// The part of `input_tokens` read from the provider's prompt cache.
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input_tokens += other.input_tokens;
        self.cache_read_tokens += other.cache_read_tokens;
        self.output_tokens += other.output_tokens;
    }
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
    /// The `index` the server numbered the call with, when it did.
    wire: Option<u64>,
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
    calls: Vec<PartialCall>,
    done: bool,
    /// A choice carried a `finish_reason`: the model ended its reply.
    finished: bool,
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

    /// The stream has ended: whatever is left unterminated is a last event
    /// too, as a server that never sends the closing blank line leaves it.
    pub fn end(&mut self) -> Vec<Piece> {
        let mut pieces = Vec::new();
        if !self.buffer.is_empty() {
            self.buffer.push(b'\n');
            pieces = self.feed(&[]);
        }
        let event = self.data.join("\n");
        self.data.clear();
        if !event.is_empty() {
            self.event(&event, &mut pieces);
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
        if choice.get("finish_reason").is_some_and(|r| !r.is_null()) {
            self.finished = true;
        }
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
            let at = self.call_at(call);
            let partial = &mut self.calls[at];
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

    /// Which call a tool-call delta belongs to. A new `id` starts a new call
    /// even when the server numbers it like the one before, or does not
    /// number it, as servers that send parallel calls do.
    fn call_at(&mut self, delta: &Value) -> usize {
        let wire = delta.get("index").and_then(Value::as_u64);
        let id = delta
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let found = match (wire, id) {
            (Some(w), id) => self.calls.iter().rposition(|c| {
                c.wire == Some(w) && id.is_none_or(|id| c.id.is_empty() || c.id == id)
            }),
            (None, Some(id)) => self.calls.iter().rposition(|c| c.id == id),
            (None, None) => self.calls.len().checked_sub(1),
        };
        found.unwrap_or_else(|| {
            self.calls.push(PartialCall {
                wire,
                ..PartialCall::default()
            });
            self.calls.len() - 1
        })
    }

    /// The reply, once the stream has ended. A call the server left no id
    /// on gets one, nine letters and digits, which Mistral's API also takes.
    pub fn finish(mut self) -> Reply {
        self.reply.tool_calls = std::mem::take(&mut self.calls)
            .into_iter()
            .filter(|c| !c.name.is_empty())
            .map(|c| ToolCall {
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

    /// Whether the reply ended as the server meant it to: it sent its end
    /// marker, or a choice said why it finished. A stream cut off before
    /// either is not a complete reply.
    pub fn is_complete(&self) -> bool {
        self.done || self.finished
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
/// input.
pub fn usage_of(usage: &Value) -> Usage {
    let n = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
    Usage {
        input_tokens: n(usage.get("prompt_tokens")),
        cache_read_tokens: n(usage
            .get("prompt_tokens_details")
            .and_then(|d| d.get("cached_tokens"))),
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
        pieces.extend(acc.end());
        (pieces, acc.finish())
    }

    fn complete(chunks: &[&str]) -> bool {
        let mut acc = Accumulator::default();
        for c in chunks {
            acc.feed(c.as_bytes());
        }
        acc.end();
        acc.is_complete()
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
    fn a_last_event_with_no_blank_line_after_it_is_read_at_the_end_of_the_stream() {
        let (pieces, reply) = run(&[
            "data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" two\"},\"finish_reason\":\"stop\"}]}",
        ]);
        assert_eq!(reply.text, "one two");
        assert_eq!(pieces.len(), 2);
    }

    #[test]
    fn a_stream_is_complete_only_with_its_end_marker_or_a_finish_reason() {
        let text = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n";
        assert!(!complete(&[text]));
        assert!(complete(&[text, "data: [DONE]\n\n"]));
        assert!(complete(&[
            text,
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n"
        ]));
        // A final marker with no blank line is still the marker.
        assert!(complete(&[text, "data: [DONE]"]));
    }

    #[test]
    fn parallel_calls_without_an_index_are_told_apart_by_their_id() {
        let (_, reply) = run(&[
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"aaaaaaaaa\",\"function\":{\"name\":\"read\",\"arguments\":\"{\\\"path\\\":\\\"a\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"bbbbbbbbb\",\"function\":{\"name\":\"ls\",\"arguments\":\"{}\"}}]}}]}\n\n",
        ]);
        assert_eq!(reply.tool_calls.len(), 2);
        assert_eq!(reply.tool_calls[0].name, "read");
        assert_eq!(reply.tool_calls[0].arguments, "{\"path\":\"a\"}");
        assert_eq!(reply.tool_calls[1].name, "ls");
    }

    #[test]
    fn calls_that_reuse_one_index_with_different_ids_stay_apart() {
        let (_, reply) = run(&[
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"aaaaaaaaa\",\"function\":{\"name\":\"read\",\"arguments\":\"{}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"bbbbbbbbb\",\"function\":{\"name\":\"ls\",\"arguments\":\"{}\"}}]}}]}\n\n",
        ]);
        assert_eq!(reply.tool_calls.len(), 2);
        assert_eq!(reply.tool_calls[1].id, "bbbbbbbbb");
    }

    #[test]
    fn only_openai_is_asked_for_stream_usage() {
        let body = |api| request_body(api, "m", "s", &[], &[], true);
        assert!(body(Api::Openai).get("stream_options").is_some());
        assert!(body(Api::Mistral).get("stream_options").is_none());
    }
}
