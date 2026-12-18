//! The mapping from the CLI's lines to normalized events. Pure: it reads
//! lines and returns what to emit and what to write back, and owns every
//! fact the session knows about the running turn.
//!
//! A line belongs to a botd turn only from the `started` of that turn's
//! message in the CLI's `command_lifecycle` lines. The CLI runs one message
//! at a time, but it also starts model turns of its own, such as one that
//! reports a finished background task. Their lines fall outside every botd
//! turn and are dropped, and a tool they ask to run is refused. A message
//! queued while such a turn runs may join it, and is then `started` part
//! way through it: from there on the turn is the user's.
//!
//! The turn ends once both the message's end (`completed` or `cancelled`)
//! and the result that answers it have arrived, in either order: the CLI
//! writes the result after the message's end when the message joined a
//! turn of its own.

use std::collections::{BTreeMap, HashMap};

use botd_provider::domain::{
    ApprovalAction, ClosedStatus, Delta, DeltaChannel, FileChange, FileChangeKind, ItemOutcome,
    ItemResult, ProviderContent, RequestDetails, RequestId, RequestOption, ThreadId, TurnId,
    TurnOutcome, Usage,
};
use botd_provider::{ProviderEvent, SessionStatus, ThreadDisposition, ids};
use serde_json::{Value, json};

use crate::wire::{
    Block, CanUseTool, ControlResponse, Line, StreamDelta, StreamEvent, System, ToolResult,
    TurnResult, UsageLimit, WireUsage, control_error, control_success,
};

/// The approval options Claude's permission prompt has, passed through as
/// the request's options. Their ids are the CLI's own `behavior` values.
/// The CLI's permission suggestions follow, as `suggestion:<n>`.
pub const ALLOW: &str = "allow";
pub const DENY: &str = "deny";
const SUGGESTION: &str = "suggestion:";

/// What one line asks the session to do.
#[derive(Clone, PartialEq, Debug)]
pub enum Step {
    Emit(ProviderEvent),
    /// The CLI answered the control request botd sent as `request_id`.
    Ack {
        request_id: String,
        result: Result<Value, String>,
    },
    /// A line to write back to the CLI.
    Reply(Value),
}

/// The session's turn as the session's calls need to see it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TurnSignal {
    pub turn: Option<TurnId>,
    /// The CLI queued the message.
    pub accepted: bool,
    /// The CLI started working on the message.
    pub started: bool,
    pub interrupt_requested: bool,
}

/// A permission prompt waiting on the user.
#[derive(Clone, PartialEq, Debug)]
struct Approval {
    /// The CLI's `request_id`, which the answer goes back under.
    native: String,
    input: Value,
    tool_use_id: Option<String>,
    suggestions: Vec<Value>,
}

/// The answer to a permission prompt, ready to send.
#[derive(Clone, PartialEq, Debug)]
pub struct Answer {
    /// The `control_response` line.
    pub reply: Value,
    /// The CLI mode the answer switches the session to, if any.
    pub mode: Option<String>,
}

/// What kind of item a tool call opened, which decides how its result maps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ToolKind {
    Command,
    FileChange,
    Tool,
}

/// Where the CLI is with a turn's message, from its `command_lifecycle`
/// lines.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Progress {
    Sent,
    Queued,
    Started,
    /// `completed`, or `cancelled` after it started.
    Ended,
}

struct Turn {
    id: TurnId,
    /// The user message's uuid, which `command_lifecycle` lines name.
    uuid: String,
    progress: Progress,
    interrupt_requested: bool,
    /// The CLI's result for the message, which the message's end reports.
    result: Option<TurnResult>,
    /// The message the stream events belong to.
    streaming: Option<String>,
    /// Settled blocks seen per message, so a block's index matches the
    /// stream's `index` for the same block.
    blocks: HashMap<String, usize>,
    /// Tool items still open, by tool use id.
    tools: BTreeMap<String, ToolKind>,
    approvals: BTreeMap<RequestId, Approval>,
    /// The latest usage limit a retry waited on, for the turn's final
    /// error to name when it resets.
    limit: Option<UsageLimit>,
    /// The account reason of the turn's final API error, in plain words: a
    /// turn that then fails says this first.
    account: Option<String>,
}

/// The mapper of one session, which hosts one thread.
pub struct Mapper {
    thread: ThreadId,
    turn: Option<Turn>,
    /// The CLI's id of the conversation, the one `--resume` takes.
    native: String,
    /// The conversation was replaced, and the next result names the new one.
    reset: bool,
}

impl Mapper {
    pub const fn new(thread: ThreadId, native: String) -> Self {
        Self {
            thread,
            turn: None,
            native,
            reset: false,
        }
    }

    /// The conversation the process runs now.
    pub fn native(&self) -> &str {
        &self.native
    }

    /// The turn whose message the CLI is working on.
    fn live(&mut self) -> Option<&mut Turn> {
        self.turn
            .as_mut()
            .filter(|t| t.progress >= Progress::Started)
    }

    /// A retry the CLI made: only its usage limit is kept, since a retry
    /// that then succeeds says nothing about how the turn ends.
    fn note_retry(&mut self, limit: Option<UsageLimit>) {
        if let (Some(turn), Some(limit)) = (self.live(), limit) {
            turn.limit = Some(limit);
        }
    }

    /// The CLI's final error for the turn: its account reason, if it has
    /// one, is what the turn's failure says first.
    fn note_error(&mut self, error: Option<&str>) {
        if let Some(turn) = self.live() {
            turn.account = account_problem(error.unwrap_or_default(), turn.limit.as_ref());
        }
    }

    pub fn signal(&self) -> TurnSignal {
        self.turn
            .as_ref()
            .map_or_else(TurnSignal::default, |t| TurnSignal {
                turn: Some(t.id),
                accepted: t.progress >= Progress::Queued,
                started: t.progress >= Progress::Started,
                interrupt_requested: t.interrupt_requested,
            })
    }

    /// A turn is being sent as the message `uuid`.
    pub fn begin(&mut self, turn: TurnId, uuid: String) {
        self.turn = Some(Turn {
            id: turn,
            uuid,
            progress: Progress::Sent,
            interrupt_requested: false,
            result: None,
            streaming: None,
            blocks: HashMap::new(),
            tools: BTreeMap::new(),
            approvals: BTreeMap::new(),
            limit: None,
            account: None,
        });
    }

    /// Forgets a turn the CLI never got.
    pub fn abandon(&mut self, turn: TurnId) {
        if self.turn.as_ref().is_some_and(|t| t.id == turn) {
            self.turn = None;
        }
    }

    /// Marks the turn's interrupt as asked for. False when `turn` is not
    /// the running turn.
    pub fn request_interrupt(&mut self, turn: TurnId) -> bool {
        match &mut self.turn {
            Some(t) if t.id == turn => {
                t.interrupt_requested = true;
                true
            }
            _ => false,
        }
    }

    /// Answers the open approval `request` with `option`, one of the
    /// options it was opened with.
    pub fn answer(&mut self, request: RequestId, option: &str) -> Result<Answer, String> {
        let approvals = &mut self.turn.as_mut().ok_or("no turn is running")?.approvals;
        let approval = approvals
            .get(&request)
            .ok_or_else(|| format!("request {request} is not open"))?;
        let not_an_option = || format!("{option} is not an option of Claude's permission prompt");
        let suggestion = match option.strip_prefix(SUGGESTION) {
            Some(n) => {
                let n: usize = n.parse().map_err(|_| not_an_option())?;
                Some(approval.suggestions.get(n).ok_or_else(not_an_option)?)
            }
            None if option == ALLOW || option == DENY => None,
            None => return Err(not_an_option()),
        };
        let mut response = if option == DENY {
            json!({"behavior": "deny", "message": "The user declined this tool call."})
        } else {
            json!({"behavior": "allow", "updatedInput": approval.input})
        };
        if let Some(suggestion) = suggestion {
            response["updatedPermissions"] = json!([suggestion]);
        }
        if let Some(id) = &approval.tool_use_id {
            response["toolUseID"] = Value::String(id.clone());
        }
        let mode = suggestion
            .filter(|s| s["type"] == "setMode")
            .and_then(|s| s["mode"].as_str())
            .map(str::to_owned);
        let reply = control_success(&approval.native, &response);
        approvals.remove(&request);
        Ok(Answer { reply, mode })
    }

    pub fn on_line(&mut self, line: Line) -> Vec<Step> {
        match line {
            Line::ControlResponse { response } => vec![match response {
                ControlResponse::Success {
                    request_id,
                    response,
                } => Step::Ack {
                    request_id,
                    result: Ok(response),
                },
                ControlResponse::Error { request_id, error } => Step::Ack {
                    request_id,
                    result: Err(error),
                },
            }],
            Line::ControlRequest {
                request_id,
                request,
            } => self.on_control_request(request_id, &request),
            Line::ControlCancelRequest { request_id } => self.on_cancel(&request_id),
            Line::CommandLifecycle {
                command_uuid,
                state,
            } => self.on_lifecycle(&command_uuid, &state),
            Line::System(System::ApiRetry { usage_limit }) => {
                self.note_retry(usage_limit);
                vec![]
            }
            Line::ConversationReset => {
                self.reset = true;
                vec![]
            }
            Line::Result(result) => {
                if let Some(id) = result.session_id.as_ref().filter(|_| self.reset) {
                    id.clone_into(&mut self.native);
                    self.reset = false;
                }
                self.on_result(result)
            }
            // Subagents' own frames: their parent's tool call stands for them.
            Line::StreamEvent {
                parent_tool_use_id: Some(_),
                ..
            }
            | Line::Assistant {
                parent_tool_use_id: Some(_),
                ..
            }
            | Line::User {
                parent_tool_use_id: Some(_),
                ..
            }
            | Line::System(System::Other)
            | Line::Other => vec![],
            // The failure the result reports, worded as a reply.
            Line::Assistant {
                is_api_error_message: true,
                error,
                ..
            } => {
                self.note_error(error.as_deref());
                vec![]
            }
            Line::StreamEvent { event, .. } => self.on_stream(event),
            Line::Assistant { message, .. } => self.on_assistant(&message.id, message.content),
            Line::User { message, .. } => self.on_tool_results(&message.tool_results()),
        }
    }

    /// The process is gone: the open turn ends, and the native thread needs
    /// a new process.
    pub fn on_exit(&mut self, stderr: &str) -> Vec<ProviderEvent> {
        let Some(turn) = self.turn.take() else {
            return vec![];
        };
        let outcome = if turn.interrupt_requested {
            TurnOutcome::Interrupted
        } else {
            let reason = stderr.trim().lines().last().unwrap_or_default();
            TurnOutcome::Failed {
                message: if reason.is_empty() {
                    "the claude process exited".to_owned()
                } else {
                    format!("the claude process exited: {reason}")
                },
            }
        };
        let mut events = self.close_tools(&turn);
        events.push(ProviderEvent::TurnEnded {
            thread: self.thread,
            turn: turn.id,
            outcome,
            disposition: ThreadDisposition::Broken,
            prompt_dropped: turn.progress < Progress::Started,
        });
        events
    }

    fn on_lifecycle(&mut self, uuid: &str, state: &str) -> Vec<Step> {
        let thread = self.thread;
        let Some(turn) = self.turn.as_mut().filter(|t| t.uuid == uuid) else {
            return vec![];
        };
        match state {
            "queued" => {
                turn.progress = turn.progress.max(Progress::Queued);
                vec![]
            }
            "started" if turn.progress < Progress::Started => {
                turn.progress = Progress::Started;
                vec![
                    Step::Emit(ProviderEvent::Status(SessionStatus::Running)),
                    Step::Emit(ProviderEvent::TurnStarted {
                        thread,
                        turn: turn.id,
                    }),
                ]
            }
            "completed" | "cancelled" if turn.progress >= Progress::Started => {
                turn.progress = Progress::Ended;
                if turn.result.is_none() {
                    return vec![];
                }
                let turn = self.turn.take().expect("the turn is open");
                self.finish(&turn)
            }
            // The CLI dropped the message before working on it.
            "cancelled" => {
                let outcome = if turn.interrupt_requested {
                    TurnOutcome::Interrupted
                } else {
                    TurnOutcome::Failed {
                        message: "Claude Code cancelled the message before it started".to_owned(),
                    }
                };
                let id = turn.id;
                self.turn = None;
                vec![
                    Step::Emit(ProviderEvent::Status(SessionStatus::Ready)),
                    Step::Emit(ProviderEvent::TurnEnded {
                        thread,
                        turn: id,
                        outcome,
                        disposition: ThreadDisposition::Reusable,
                        prompt_dropped: true,
                    }),
                ]
            }
            _ => vec![],
        }
    }

    fn on_stream(&mut self, event: StreamEvent) -> Vec<Step> {
        let thread = self.thread;
        let Some(turn) = self.live() else {
            return vec![];
        };
        match event {
            StreamEvent::MessageStart { message } => {
                turn.streaming = Some(message.id);
                vec![]
            }
            StreamEvent::ContentBlockDelta { index, delta } => {
                let Some(message) = &turn.streaming else {
                    return vec![];
                };
                let (channel, text) = match delta {
                    StreamDelta::TextDelta { text } => (DeltaChannel::AssistantText, text),
                    StreamDelta::ThinkingDelta { thinking } => (DeltaChannel::Reasoning, thinking),
                    StreamDelta::Other => return vec![],
                };
                vec![Step::Emit(ProviderEvent::Delta(Delta {
                    thread,
                    turn: turn.id,
                    item: ids::item(thread, turn.id, &block_id(message, index)),
                    channel,
                    text,
                }))]
            }
            StreamEvent::Other => vec![],
        }
    }

    fn on_assistant(&mut self, message: &str, blocks: Vec<Block>) -> Vec<Step> {
        let thread = self.thread;
        let Some(turn) = self.live() else {
            return vec![];
        };
        let mut steps = Vec::new();
        for block in blocks {
            let seen = turn.blocks.entry(message.to_owned()).or_default();
            let index = *seen;
            *seen += 1;
            let settled = Some(ItemOutcome {
                status: ClosedStatus::Completed,
                result: None,
            });
            let (native, content, outcome) = match block {
                Block::Text { text } => (
                    block_id(message, index),
                    ProviderContent::AssistantMessage { text },
                    settled,
                ),
                Block::Thinking { thinking } if !thinking.is_empty() => (
                    block_id(message, index),
                    ProviderContent::Reasoning { text: thinking },
                    settled,
                ),
                Block::ToolUse { id, name, input } => {
                    let (kind, content) = tool_content(name, input);
                    turn.tools.insert(id.clone(), kind);
                    (id, content, None)
                }
                Block::Thinking { .. } | Block::Other => continue,
            };
            steps.push(Step::Emit(ProviderEvent::Item {
                thread,
                turn: turn.id,
                item: ids::item(thread, turn.id, &native),
                content,
                outcome,
            }));
        }
        steps
    }

    fn on_tool_results(&mut self, results: &[ToolResult]) -> Vec<Step> {
        let thread = self.thread;
        let Some(turn) = self.live() else {
            return vec![];
        };
        let mut steps = Vec::new();
        for done in results {
            let Some(kind) = turn.tools.remove(&done.tool_use_id) else {
                continue;
            };
            let status = if done.is_error {
                ClosedStatus::Failed
            } else {
                ClosedStatus::Completed
            };
            let result = match kind {
                ToolKind::Command => Some(ItemResult::Command {
                    output: done.text(),
                    // Claude reports no exit code, only whether it failed.
                    exit_code: None,
                }),
                ToolKind::Tool => Some(ItemResult::Tool {
                    output: done.content.clone(),
                    is_error: done.is_error,
                }),
                ToolKind::FileChange => None,
            };
            steps.push(Step::Emit(ProviderEvent::ItemClosed {
                thread,
                turn: turn.id,
                item: ids::item(thread, turn.id, &done.tool_use_id),
                outcome: ItemOutcome { status, result },
            }));
        }
        steps
    }

    fn on_result(&mut self, result: TurnResult) -> Vec<Step> {
        let Some(turn) = self.live() else {
            return vec![];
        };
        // A result that names no message is the running turn's own, as
        // long as the message has not ended.
        let ended = turn.progress == Progress::Ended;
        if !result.answers(&turn.uuid).unwrap_or(!ended) {
            return vec![];
        }
        turn.result = Some(result);
        if !ended {
            return vec![];
        }
        let turn = self.turn.take().expect("the turn is open");
        self.finish(&turn)
    }

    /// The message's end: the turn ends with what the CLI's result said.
    fn finish(&self, turn: &Turn) -> Vec<Step> {
        let outcome = match &turn.result {
            _ if turn.interrupt_requested => TurnOutcome::Interrupted,
            Some(r) if !r.is_error && r.subtype == "success" => TurnOutcome::Completed,
            Some(r) => TurnOutcome::Failed {
                message: match &turn.account {
                    Some(account) => format!("{account}\n\n{}", failure(r)),
                    None => failure(r),
                },
            },
            None => TurnOutcome::Failed {
                message: "Claude Code ended the turn without a result".to_owned(),
            },
        };
        let mut events = self.close_tools(turn);
        if let Some(usage) = turn.result.as_ref().and_then(|r| r.usage) {
            events.push(ProviderEvent::Usage {
                thread: self.thread,
                turn: turn.id,
                usage: usage_of(usage),
            });
        }
        events.push(ProviderEvent::Status(SessionStatus::Ready));
        events.push(ProviderEvent::TurnEnded {
            thread: self.thread,
            turn: turn.id,
            outcome,
            disposition: ThreadDisposition::Reusable,
            prompt_dropped: false,
        });
        events.into_iter().map(Step::Emit).collect()
    }

    fn on_control_request(&mut self, request_id: String, request: &Value) -> Vec<Step> {
        let subtype = request.get("subtype").and_then(Value::as_str);
        let thread = self.thread;
        if subtype == Some("can_use_tool") && self.live().is_none() {
            // A model turn the CLI started itself: nobody asked for it, so
            // nobody is there to approve its tools.
            return vec![Step::Reply(control_success(
                &request_id,
                &json!({
                    "behavior": "deny",
                    "message": "botd runs tools only in a turn its user started, and this is not one.",
                }),
            ))];
        }
        let (Some("can_use_tool"), Some(turn)) = (subtype, self.live()) else {
            // Hooks, MCP messages and the like: botd configures none of
            // them, so it refuses rather than leave the CLI waiting.
            let what = subtype.unwrap_or("this request");
            return vec![Step::Reply(control_error(
                &request_id,
                &format!("botd does not handle {what} here"),
            ))];
        };
        let Ok(ask) = serde_json::from_value::<CanUseTool>(request.clone()) else {
            return vec![Step::Reply(control_error(
                &request_id,
                "botd could not read the can_use_tool request",
            ))];
        };
        let request = ids::request(thread, turn.id, &request_id);
        let details = approval_details(&ask);
        turn.approvals.insert(
            request,
            Approval {
                native: request_id,
                input: ask.input,
                tool_use_id: ask.tool_use_id,
                suggestions: ask.permission_suggestions,
            },
        );
        vec![
            Step::Emit(ProviderEvent::Status(SessionStatus::Waiting)),
            Step::Emit(ProviderEvent::RequestOpened {
                thread,
                turn: turn.id,
                request,
                details,
            }),
        ]
    }

    fn on_cancel(&mut self, native: &str) -> Vec<Step> {
        let thread = self.thread;
        let Some(turn) = self.live() else {
            return vec![];
        };
        let Some(request) = turn
            .approvals
            .iter()
            .find(|(_, a)| a.native == native)
            .map(|(r, _)| *r)
        else {
            return vec![];
        };
        turn.approvals.remove(&request);
        vec![
            Step::Emit(ProviderEvent::RequestWithdrawn {
                thread,
                turn: turn.id,
                request,
            }),
            Step::Emit(ProviderEvent::Status(SessionStatus::Running)),
        ]
    }

    /// Closes the tool items a turn left open, as interrupted.
    fn close_tools(&self, turn: &Turn) -> Vec<ProviderEvent> {
        turn.tools
            .keys()
            .map(|id| ProviderEvent::ItemClosed {
                thread: self.thread,
                turn: turn.id,
                item: ids::item(self.thread, turn.id, id),
                outcome: ItemOutcome {
                    status: ClosedStatus::Interrupted,
                    result: None,
                },
            })
            .collect()
    }
}

/// The native id of a message's text or thinking block.
fn block_id(message: &str, index: usize) -> String {
    format!("{message}:{index}")
}

fn tool_content(name: String, input: Value) -> (ToolKind, ProviderContent) {
    let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
    match name.as_str() {
        "Bash" => {
            if let Some(command) = text("command") {
                return (ToolKind::Command, ProviderContent::Command { command });
            }
        }
        // Edit changes a file that exists. Write may create one or replace
        // one, which its input does not say, so it stays a tool call.
        "Edit" | "MultiEdit" => {
            if let Some(path) = text("file_path") {
                return (
                    ToolKind::FileChange,
                    ProviderContent::FileChange {
                        files: vec![FileChange {
                            path,
                            change: FileChangeKind::Modify,
                        }],
                    },
                );
            }
        }
        _ => {}
    }
    (ToolKind::Tool, ProviderContent::Tool { name, input })
}

fn approval_details(ask: &CanUseTool) -> RequestDetails {
    let action = match ask.tool_name.as_str() {
        "Bash" => ApprovalAction::Command,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ApprovalAction::FileChange,
        "Read" | "Glob" | "Grep" => ApprovalAction::FileRead,
        _ => ApprovalAction::Tool,
    };
    let subject = ["command", "file_path", "notebook_path", "pattern", "url"]
        .iter()
        .find_map(|key| ask.input.get(key).and_then(Value::as_str));
    let summary = match subject {
        Some(subject) => format!("{}: {subject}", ask.tool_name),
        None => ask.tool_name.clone(),
    };
    let mut options = vec![RequestOption {
        id: ALLOW.to_owned(),
        label: "Allow".to_owned(),
        description: None,
    }];
    options.extend(
        ask.permission_suggestions
            .iter()
            .enumerate()
            .map(|(n, s)| RequestOption {
                id: format!("{SUGGESTION}{n}"),
                label: suggestion_label(s),
                description: None,
            }),
    );
    options.push(RequestOption {
        id: DENY.to_owned(),
        label: "Deny".to_owned(),
        description: None,
    });
    RequestDetails::Approval {
        action,
        summary,
        options,
    }
}

/// Words for one of the CLI's permission suggestions, which allow the call
/// and change what the CLI asks about from then on.
fn suggestion_label(suggestion: &Value) -> String {
    let text = |key: &str| suggestion[key].as_str().unwrap_or_default();
    let list = |key: &str, f: fn(&Value) -> Option<String>| {
        suggestion[key]
            .as_array()
            .map(|items| items.iter().filter_map(f).collect::<Vec<_>>().join(", "))
            .unwrap_or_default()
    };
    let scope = match text("destination") {
        "localSettings" => "in this project's local settings",
        "projectSettings" => "in this project's shared settings",
        "userSettings" => "in your user settings",
        _ => "for this session",
    };
    let change = match text("type") {
        "addRules" | "replaceRules" => {
            let rules = list("rules", |r| {
                let tool = r["toolName"].as_str()?;
                Some(match r["ruleContent"].as_str() {
                    Some(content) => format!("{tool}({content})"),
                    None => tool.to_owned(),
                })
            });
            format!("always {} {rules}", text("behavior"))
        }
        "addDirectories" => format!(
            "allow access to {}",
            list("directories", |d| d.as_str().map(str::to_owned))
        ),
        "setMode" => format!("switch to {} mode", text("mode")),
        other => format!("apply {other}"),
    };
    format!("Allow, and {change} {scope}")
}

/// A failed call's cause in plain words, when it is the account's usage or
/// standing. A passing fault, such as an overloaded server, has none, and a
/// sign-in failure has none because the CLI's own text already says it.
fn account_problem(error: &str, limit: Option<&UsageLimit>) -> Option<String> {
    let text = match error {
        "billing_error" => {
            "Anthropic refused this turn for billing: the account has no usage or credit left for it.".to_owned()
        }
        "account_on_hold" => "Anthropic has put this Claude account on hold.".to_owned(),
        "rate_limit" => match limit.filter(|l| l.resets_at.is_some()) {
            Some(limit) => format!(
                "The Claude {}usage limit is reached. It resets at {}.",
                limit
                    .rate_limit_type
                    .as_deref()
                    .map(|kind| format!("{} ", kind.replace('_', "-")))
                    .unwrap_or_default(),
                utc(limit.resets_at.unwrap_or_default())
            ),
            None => "Claude's rate limit was reached.".to_owned(),
        },
        _ => return None,
    };
    Some(text)
}

/// Unix seconds as `2026-12-18 15:00 UTC`.
fn utc(seconds: i64) -> String {
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's days_from_civil, inverted.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{day:02} {:02}:{:02} UTC",
        rest / 3_600,
        rest % 3_600 / 60
    )
}

fn failure(result: &TurnResult) -> String {
    if let Some(text) = result.result.as_deref().filter(|t| !t.trim().is_empty()) {
        return text.to_owned();
    }
    if !result.errors.is_empty() {
        return result.errors.join("\n");
    }
    format!("Claude Code ended the turn with {}", result.subtype)
}

/// Claude's disjoint input counts, folded as [`Usage`] defines them.
const fn usage_of(wire: WireUsage) -> Usage {
    Usage {
        input_tokens: wire.input_tokens
            + wire.cache_read_input_tokens
            + wire.cache_creation_input_tokens,
        cache_read_tokens: wire.cache_read_input_tokens,
        cache_write_tokens: wire.cache_creation_input_tokens,
        output_tokens: wire.output_tokens,
    }
}
