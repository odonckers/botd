//! Maps what pi reports while a turn runs to botd's provider events.
//!
//! A record is mapped only while a turn is open: pi also writes records for
//! a compaction, a session switch or an extension, and none of them belongs
//! to a turn. The turn itself ends at `agent_settled`, never at `agent_end`,
//! because pi can still retry, compact and run queued messages after the
//! run that `agent_end` closes.

use std::collections::BTreeMap;
use std::path::PathBuf;

use botd_provider::domain::{
    ClosedStatus, Delta, DeltaChannel, FileChange, FileChangeKind, ItemOutcome, ItemResult,
    ProviderContent, ThreadId, TurnId, TurnOutcome, Usage,
};
use botd_provider::{ProviderEvent, ThreadDisposition, ids};
use serde_json::{Value, json};

use crate::redact::Redactor;
use crate::wire::{self, Block, Frame, Message, StreamEvent};

pub struct Mapper {
    thread: ThreadId,
    /// The folder pi runs in, to tell a file a tool creates from one it
    /// changes.
    cwd: PathBuf,
    redactor: Redactor,
    turn: Option<TurnState>,
}

struct TurnState {
    turn: TurnId,
    /// Numbers the assistant messages, whose content blocks have no id.
    message: u64,
    tools: BTreeMap<String, ToolState>,
    usage: Usage,
    /// How the last assistant message stopped, and what it said about it.
    last_stop: Option<(String, Option<String>)>,
}

struct ToolState {
    content: ProviderContent,
    /// The output so far of a command, as the last update showed it.
    shown: String,
    open: bool,
}

impl Mapper {
    pub const fn new(thread: ThreadId, cwd: PathBuf, redactor: Redactor) -> Self {
        Self {
            thread,
            cwd,
            redactor,
            turn: None,
        }
    }

    pub fn active(&self) -> Option<TurnId> {
        self.turn.as_ref().map(|t| t.turn)
    }

    pub fn begin(&mut self, turn: TurnId) -> ProviderEvent {
        self.turn = Some(TurnState {
            turn,
            message: 0,
            tools: BTreeMap::new(),
            usage: Usage::default(),
            last_stop: None,
        });
        ProviderEvent::TurnStarted {
            thread: self.thread,
            turn,
        }
    }

    /// Forgets a turn pi never got.
    pub fn abandon(&mut self) {
        self.turn = None;
    }

    /// How the turn ended, once pi settled: aborted, or by the way the last
    /// assistant message stopped.
    pub fn outcome(&self, aborted: bool) -> TurnOutcome {
        let stop = self.turn.as_ref().and_then(|t| t.last_stop.as_ref());
        match stop {
            _ if aborted => TurnOutcome::Interrupted,
            Some((reason, _)) if reason == "aborted" => TurnOutcome::Interrupted,
            Some((reason, message)) if reason == "error" => TurnOutcome::Failed {
                message: self.redactor.string(
                    message
                        .clone()
                        .unwrap_or_else(|| "the model request failed".to_owned()),
                ),
            },
            Some((reason, _)) if reason == "length" => TurnOutcome::Failed {
                message: "the model reached its output limit".to_owned(),
            },
            _ => TurnOutcome::Completed,
        }
    }

    pub fn on_frame(&mut self, frame: Frame) -> Vec<ProviderEvent> {
        let thread = self.thread;
        let Some(state) = &mut self.turn else {
            return Vec::new();
        };
        let mut out = Vec::new();
        match frame {
            Frame::MessageStart { message } if message.role == "assistant" => {
                state.message += 1;
            }
            Frame::MessageUpdate {
                assistant_message_event,
            } => match assistant_message_event {
                StreamEvent::TextDelta {
                    content_index,
                    delta,
                } => state.delta(
                    thread,
                    &self.redactor,
                    false,
                    content_index,
                    delta,
                    &mut out,
                ),
                StreamEvent::ThinkingDelta {
                    content_index,
                    delta,
                } => state.delta(thread, &self.redactor, true, content_index, delta, &mut out),
                StreamEvent::Other => {}
            },
            Frame::MessageEnd { message } if message.role == "assistant" => {
                state.message_end(thread, &self.redactor, &message, &mut out);
            }
            Frame::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args,
            } => {
                let content = content_of(&self.cwd, &tool_name, self.redactor.value(args));
                let item = ids::item(thread, state.turn, &format!("tool:{tool_call_id}"));
                state.tools.insert(
                    tool_call_id,
                    ToolState {
                        content: content.clone(),
                        shown: String::new(),
                        open: true,
                    },
                );
                out.push(ProviderEvent::Item {
                    thread,
                    turn: state.turn,
                    item,
                    content,
                    outcome: None,
                });
            }
            Frame::ToolExecutionUpdate {
                tool_call_id,
                partial_result,
            } => {
                let text = self.redactor.string(wire::result_text(&partial_result));
                if let Some(tool) = state.tools.get_mut(&tool_call_id)
                    && matches!(tool.content, ProviderContent::Command { .. })
                    && let Some(text) = tool.fresh(text)
                {
                    out.push(ProviderEvent::Delta(Delta {
                        thread,
                        turn: state.turn,
                        item: ids::item(thread, state.turn, &format!("tool:{tool_call_id}")),
                        channel: DeltaChannel::CommandOutput,
                        text,
                    }));
                }
            }
            Frame::ToolExecutionEnd {
                tool_call_id,
                result,
                is_error,
            } => {
                if let Some(tool) = state.tools.get_mut(&tool_call_id)
                    && tool.open
                {
                    tool.open = false;
                    out.push(ProviderEvent::ItemClosed {
                        thread,
                        turn: state.turn,
                        item: ids::item(thread, state.turn, &format!("tool:{tool_call_id}")),
                        outcome: outcome_of(&tool.content, &self.redactor, result, is_error),
                    });
                }
            }
            _ => {}
        }
        out
    }

    /// Settles everything the turn left open and reports it ended. Nothing
    /// when no turn is open, so a second report of one end is harmless.
    pub fn end(
        &mut self,
        outcome: TurnOutcome,
        disposition: ThreadDisposition,
    ) -> Vec<ProviderEvent> {
        let thread = self.thread;
        let Some(state) = self.turn.take() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (native, tool) in &state.tools {
            if tool.open {
                out.push(ProviderEvent::ItemClosed {
                    thread,
                    turn: state.turn,
                    item: ids::item(thread, state.turn, &format!("tool:{native}")),
                    outcome: ItemOutcome {
                        status: ClosedStatus::Interrupted,
                        result: None,
                    },
                });
            }
        }
        out.push(ProviderEvent::TurnEnded {
            thread,
            turn: state.turn,
            outcome,
            disposition,
            prompt_dropped: false,
        });
        out
    }
}

impl ToolState {
    /// The part of `output` not shown yet. A tool's partial result may
    /// replace or extend the one before it, so a result that continues the
    /// last one gives only its tail, and any other is shown whole.
    fn fresh(&mut self, output: String) -> Option<String> {
        let text = match output.strip_prefix(&self.shown) {
            Some(tail) => tail.to_owned(),
            None => output.clone(),
        };
        self.shown = output;
        (!text.is_empty()).then_some(text)
    }
}

impl TurnState {
    fn delta(
        &self,
        thread: ThreadId,
        redactor: &Redactor,
        reasoning: bool,
        index: u64,
        text: String,
        out: &mut Vec<ProviderEvent>,
    ) {
        if text.is_empty() {
            return;
        }
        out.push(ProviderEvent::Delta(Delta {
            thread,
            turn: self.turn,
            item: self.block_item(thread, reasoning, index),
            channel: if reasoning {
                DeltaChannel::Reasoning
            } else {
                DeltaChannel::AssistantText
            },
            text: redactor.string(text),
        }));
    }

    fn block_item(
        &self,
        thread: ThreadId,
        reasoning: bool,
        index: u64,
    ) -> botd_provider::domain::ItemId {
        let kind = if reasoning { "thinking" } else { "text" };
        ids::item(
            thread,
            self.turn,
            &format!("{kind}:{}:{index}", self.message),
        )
    }

    /// Records an assistant message's text and thinking whole, as pi's
    /// `message_end` gives them, and the turn's usage so far.
    fn message_end(
        &mut self,
        thread: ThreadId,
        redactor: &Redactor,
        message: &Message,
        out: &mut Vec<ProviderEvent>,
    ) {
        for (index, block) in (0u64..).zip(message.blocks()) {
            let (reasoning, text) = match block {
                Block::Text { text } => (false, text),
                Block::Thinking { thinking } => (true, thinking),
                Block::Other => continue,
            };
            if text.is_empty() {
                continue;
            }
            let text = redactor.string(text);
            out.push(ProviderEvent::Item {
                thread,
                turn: self.turn,
                item: self.block_item(thread, reasoning, index),
                content: if reasoning {
                    ProviderContent::Reasoning { text }
                } else {
                    ProviderContent::AssistantMessage { text }
                },
                outcome: Some(ItemOutcome {
                    status: ClosedStatus::Completed,
                    result: None,
                }),
            });
        }
        if let Some(u) = message.usage {
            // pi's `input` leaves out what the cache supplied.
            let before = self.usage;
            self.usage.input_tokens += u.input + u.cache_read + u.cache_write;
            self.usage.cache_read_tokens += u.cache_read;
            self.usage.cache_write_tokens += u.cache_write;
            self.usage.output_tokens += u.output;
            if self.usage != before {
                out.push(ProviderEvent::Usage {
                    thread,
                    turn: self.turn,
                    usage: self.usage,
                });
            }
        }
        if let Some(reason) = &message.stop_reason {
            self.last_stop = Some((reason.clone(), message.error.clone()));
        }
    }
}

/// What a tool call is, from its name and the arguments pi gave it.
fn content_of(cwd: &std::path::Path, name: &str, args: Value) -> ProviderContent {
    let path = args.get("path").and_then(Value::as_str);
    match (name, path) {
        ("bash", _) => ProviderContent::Command {
            command: args
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        ("edit", Some(path)) => file_change(path, FileChangeKind::Modify),
        ("write", Some(path)) => file_change(
            path,
            if cwd.join(path).exists() {
                FileChangeKind::Modify
            } else {
                FileChangeKind::Add
            },
        ),
        _ => ProviderContent::Tool {
            name: name.to_owned(),
            input: if args.is_null() { json!({}) } else { args },
        },
    }
}

fn file_change(path: &str, change: FileChangeKind) -> ProviderContent {
    ProviderContent::FileChange {
        files: vec![FileChange {
            path: path.to_owned(),
            change,
        }],
    }
}

fn outcome_of(
    content: &ProviderContent,
    redactor: &Redactor,
    result: Value,
    is_error: bool,
) -> ItemOutcome {
    let status = if is_error {
        ClosedStatus::Failed
    } else {
        ClosedStatus::Completed
    };
    let result = match content {
        ProviderContent::Command { .. } => Some(ItemResult::Command {
            output: redactor.string(wire::result_text(&result)),
            exit_code: result
                .get("structuredContent")
                .and_then(|s| s.get("exit_code"))
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok()),
        }),
        ProviderContent::Tool { .. } => Some(ItemResult::Tool {
            output: redactor.value(result),
            is_error,
        }),
        _ => None,
    };
    ItemOutcome { status, result }
}
