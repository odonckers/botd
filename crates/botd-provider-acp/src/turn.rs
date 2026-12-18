//! Maps what an agent reports during a turn, its `session/update`
//! notifications, to botd's provider events.
//!
//! An update is mapped only while a turn is open. `session/load` replays the
//! whole conversation as updates, and an agent may say something unasked
//! when a session opens; neither belongs to a turn.

use std::collections::BTreeMap;

use botd_provider::domain::{
    ClosedStatus, Delta, DeltaChannel, FileChange, FileChangeKind, ItemOutcome, ItemResult,
    ProviderContent, ThreadId, TurnId, TurnOutcome, Usage,
};
use botd_provider::{ProviderEvent, ThreadDisposition, ids};
use serde_json::{Value, json};

use crate::wire::{PlanEntry, PromptUsage, ToolFields, Update};

pub struct Mapper {
    thread: ThreadId,
    turn: Option<TurnState>,
}

struct TurnState {
    turn: TurnId,
    /// Numbers the runs of text and plans, which have no native id.
    run: u64,
    last_plan: String,
    text: Option<OpenText>,
    tools: BTreeMap<String, ToolState>,
}

/// A run of message or thought chunks not yet settled into an item.
struct OpenText {
    native: String,
    reasoning: bool,
    text: String,
}

struct ToolState {
    content: ProviderContent,
    output: String,
    raw_output: Option<Value>,
    open: bool,
}

impl Mapper {
    pub const fn new(thread: ThreadId) -> Self {
        Self { thread, turn: None }
    }

    pub fn active(&self) -> Option<TurnId> {
        self.turn.as_ref().map(|t| t.turn)
    }

    pub fn begin(&mut self, turn: TurnId) -> ProviderEvent {
        self.turn = Some(TurnState {
            turn,
            run: 0,
            last_plan: String::new(),
            text: None,
            tools: BTreeMap::new(),
        });
        ProviderEvent::TurnStarted {
            thread: self.thread,
            turn,
        }
    }

    /// Forgets a turn the agent never got.
    pub fn abandon(&mut self) {
        self.turn = None;
    }

    pub fn on_update(&mut self, update: Update) -> Vec<ProviderEvent> {
        let thread = self.thread;
        let Some(state) = &mut self.turn else {
            return Vec::new();
        };
        let mut out = Vec::new();
        match update {
            Update::AgentMessageChunk { content } => {
                state.chunk(thread, false, content.text, &mut out);
            }
            Update::AgentThoughtChunk { content } => {
                state.chunk(thread, true, content.text, &mut out);
            }
            Update::ToolCall(fields) | Update::ToolCallUpdate(fields) => {
                state.settle_text(thread, &mut out);
                state.tool(thread, &fields, &mut out);
            }
            Update::Plan { entries } => {
                state.settle_text(thread, &mut out);
                state.plan(thread, &entries, &mut out);
            }
            Update::CurrentModeUpdate { .. } | Update::Other => {}
        }
        out
    }

    /// Settles everything the turn left open and reports it ended. Nothing
    /// when no turn is open, so a second report of one end is harmless.
    pub fn end(
        &mut self,
        outcome: TurnOutcome,
        disposition: ThreadDisposition,
        usage: Option<&PromptUsage>,
    ) -> Vec<ProviderEvent> {
        let thread = self.thread;
        let Some(mut state) = self.turn.take() else {
            return Vec::new();
        };
        let turn = state.turn;
        let mut out = Vec::new();
        state.settle_text(thread, &mut out);
        for (native, tool) in &state.tools {
            if tool.open {
                out.push(ProviderEvent::ItemClosed {
                    thread,
                    turn,
                    item: ids::item(thread, turn, &format!("tool:{native}")),
                    outcome: ItemOutcome {
                        status: ClosedStatus::Interrupted,
                        result: None,
                    },
                });
            }
        }
        if let Some(u) = usage {
            out.push(ProviderEvent::Usage {
                thread,
                turn,
                usage: Usage {
                    input_tokens: u.input_tokens,
                    cache_read_tokens: u.cached_read_tokens,
                    cache_write_tokens: u.cached_write_tokens,
                    output_tokens: u.output_tokens,
                },
            });
        }
        out.push(ProviderEvent::TurnEnded {
            thread,
            turn,
            outcome,
            disposition,
            prompt_dropped: false,
        });
        out
    }
}

const COMPLETED: ItemOutcome = ItemOutcome {
    status: ClosedStatus::Completed,
    result: None,
};

impl TurnState {
    fn chunk(
        &mut self,
        thread: ThreadId,
        reasoning: bool,
        text: Option<String>,
        out: &mut Vec<ProviderEvent>,
    ) {
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            return;
        };
        if self
            .text
            .as_ref()
            .is_some_and(|open| open.reasoning != reasoning)
        {
            self.settle_text(thread, out);
        }
        let run = self.run;
        let open = self.text.get_or_insert_with(|| OpenText {
            native: format!("{}:{run}", if reasoning { "thought" } else { "message" }),
            reasoning,
            text: String::new(),
        });
        open.text.push_str(&text);
        out.push(ProviderEvent::Delta(Delta {
            thread,
            turn: self.turn,
            item: ids::item(thread, self.turn, &open.native),
            channel: if reasoning {
                DeltaChannel::Reasoning
            } else {
                DeltaChannel::AssistantText
            },
            text,
        }));
    }

    /// Records the open run of text as an item, whole.
    fn settle_text(&mut self, thread: ThreadId, out: &mut Vec<ProviderEvent>) {
        let Some(open) = self.text.take() else {
            return;
        };
        self.run += 1;
        out.push(ProviderEvent::Item {
            thread,
            turn: self.turn,
            item: ids::item(thread, self.turn, &open.native),
            content: if open.reasoning {
                ProviderContent::Reasoning { text: open.text }
            } else {
                ProviderContent::AssistantMessage { text: open.text }
            },
            outcome: Some(COMPLETED),
        });
    }

    fn plan(&mut self, thread: ThreadId, entries: &[PlanEntry], out: &mut Vec<ProviderEvent>) {
        let text = entries
            .iter()
            .map(|e| {
                let mark = match e.status.as_str() {
                    "completed" => "x",
                    "in_progress" => "~",
                    _ => " ",
                };
                format!("- [{mark}] {}", e.content)
            })
            .collect::<Vec<_>>()
            .join("\n");
        if text == self.last_plan {
            return;
        }
        self.run += 1;
        out.push(ProviderEvent::Item {
            thread,
            turn: self.turn,
            item: ids::item(thread, self.turn, &format!("plan:{}", self.run)),
            content: ProviderContent::Plan { text: text.clone() },
            outcome: Some(COMPLETED),
        });
        self.last_plan = text;
    }

    fn tool(&mut self, thread: ThreadId, fields: &ToolFields, out: &mut Vec<ProviderEvent>) {
        let native = fields.tool_call_id.clone();
        let item = ids::item(thread, self.turn, &format!("tool:{native}"));
        let known = self.tools.contains_key(&native);
        let tool = self.tools.entry(native).or_insert_with(|| ToolState {
            content: content_of(fields),
            output: String::new(),
            raw_output: None,
            open: true,
        });
        if let Some(blocks) = &fields.content {
            let text = blocks
                .iter()
                .filter(|b| b.kind == "content")
                .filter_map(|b| b.content.as_ref()?.text.as_deref())
                .collect::<Vec<_>>()
                .join("\n");
            tool.output = text;
        }
        if fields.raw_output.is_some() {
            tool.raw_output.clone_from(&fields.raw_output);
        }
        let closed = match fields.status.as_deref() {
            Some("completed") => Some(ClosedStatus::Completed),
            Some("failed") => Some(ClosedStatus::Failed),
            _ => None,
        };
        let outcome = closed.map(|status| outcome_of(tool, status));
        if !known {
            out.push(ProviderEvent::Item {
                thread,
                turn: self.turn,
                item,
                content: tool.content.clone(),
                outcome: outcome.clone(),
            });
        } else if let (true, Some(outcome)) = (tool.open, outcome.clone()) {
            out.push(ProviderEvent::ItemClosed {
                thread,
                turn: self.turn,
                item,
                outcome,
            });
        }
        if outcome.is_some() {
            tool.open = false;
        }
    }
}

/// What a tool call is, from the kind and input the agent gave when it
/// started it.
fn content_of(fields: &ToolFields) -> ProviderContent {
    let title = fields.title.clone().unwrap_or_default();
    match fields.kind.as_deref() {
        Some("execute") => ProviderContent::Command {
            command: command_of(fields.raw_input.as_ref()).unwrap_or(title),
        },
        Some(kind @ ("edit" | "delete" | "move")) => ProviderContent::FileChange {
            files: files_of(kind, fields),
        },
        other => ProviderContent::Tool {
            name: if title.is_empty() {
                other.unwrap_or("tool").to_owned()
            } else {
                title
            },
            input: fields.raw_input.clone().unwrap_or_else(|| json!({})),
        },
    }
}

fn command_of(input: Option<&Value>) -> Option<String> {
    match input?.get("command")? {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => Some(
            parts
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    }
}

fn files_of(kind: &str, fields: &ToolFields) -> Vec<FileChange> {
    let diffs = fields
        .content
        .iter()
        .flatten()
        .filter(|b| b.kind == "diff")
        .filter_map(|b| Some((b.path.clone()?, b.old_text.is_none())));
    let located = fields.locations.iter().map(|l| (l.path.clone(), false));
    let mut files: Vec<FileChange> = Vec::new();
    for (path, is_new) in diffs.chain(located) {
        if files.iter().any(|f| f.path == path) {
            continue;
        }
        let change = match (kind, is_new) {
            ("delete", _) => FileChangeKind::Delete,
            (_, true) => FileChangeKind::Add,
            _ => FileChangeKind::Modify,
        };
        files.push(FileChange { path, change });
    }
    files
}

fn outcome_of(tool: &ToolState, status: ClosedStatus) -> ItemOutcome {
    let result = match &tool.content {
        ProviderContent::Command { .. } => Some(ItemResult::Command {
            output: tool.output.clone(),
            exit_code: tool
                .raw_output
                .as_ref()
                .and_then(|o| o.get("exit_code").or_else(|| o.get("exitCode")))
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok()),
        }),
        ProviderContent::Tool { .. } => Some(ItemResult::Tool {
            output: tool
                .raw_output
                .clone()
                .unwrap_or_else(|| Value::String(tool.output.clone())),
            is_error: status == ClosedStatus::Failed,
        }),
        _ => None,
    };
    ItemOutcome { status, result }
}
