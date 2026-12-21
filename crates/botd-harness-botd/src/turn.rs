//! One turn, as botd runs it: botd-loop's loop, with botd's tools, items,
//! approvals and harness events on its callbacks.

use std::sync::Arc;
use std::time::Duration;

use botd_harness::domain::{
    ApprovalAction, ClosedStatus, Delta, DeltaChannel, FileChange, FileChangeKind, HarnessContent,
    ItemOutcome, ItemResult, ObservationGap, PermissionMode, ProviderFeature, RequestDetails,
    RequestOption, ThreadId, ToolDecision, ToolKind, TurnId, TurnObservation, TurnOutcome, Usage,
};
use botd_harness::{HarnessEvent, SessionStatus, ThreadDisposition, ids};
use botd_loop::{Event, Host, Message, Stop, ToolCall, ToolDef};
use botd_loop_tools::{command, files};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::catalog;
use crate::driver::Config;
use crate::mcp::{self, McpTool};
use crate::run::Runner;
use crate::session::{Active, Inner, ThreadState, lock};

/// The ids of the two options of an approval.
pub const ALLOW: &str = "allow";
pub const DENY: &str = "deny";

fn record<T: Ord>(
    field: &mut Result<std::collections::BTreeSet<T>, ObservationGap>,
    value: T,
) -> bool {
    if let Ok(values) = field {
        values.insert(value)
    } else {
        *field = Ok([value].into_iter().collect());
        true
    }
}

pub struct TurnCtx {
    evidence: tokio::sync::Mutex<TurnObservation>,
    inner: Arc<Inner>,
    thread: Arc<ThreadState>,
    active: Arc<Active>,
    tx: mpsc::Sender<HarnessEvent>,
    thread_id: ThreadId,
    turn: TurnId,
}

impl TurnCtx {
    pub fn new(
        inner: Arc<Inner>,
        thread: Arc<ThreadState>,
        active: Arc<Active>,
        tx: mpsc::Sender<HarnessEvent>,
        turn: TurnId,
    ) -> Self {
        Self {
            evidence: tokio::sync::Mutex::new(TurnObservation {
                offered: Err(ObservationGap::Unobserved),
                enforcement: Err(ObservationGap::Unobserved),
                provider: Err(ObservationGap::Unobserved),
            }),
            thread_id: thread.id,
            inner,
            thread,
            active,
            tx,
            turn,
        }
    }

    fn config(&self) -> &Config {
        &self.inner.config
    }

    /// Sends an event, waiting for room. A receiver that is gone means the
    /// engine dropped the session, so the turn stops.
    async fn emit(&self, event: HarnessEvent) {
        if self.tx.send(event).await.is_err() {
            self.active.cancel.cancel();
        }
    }

    async fn delta(&self, item: botd_harness::domain::ItemId, channel: DeltaChannel, text: String) {
        self.emit(HarnessEvent::Delta(Delta {
            thread: self.thread_id,
            turn: self.turn,
            item,
            channel,
            text,
        }))
        .await;
    }

    fn item_id(&self, native: &str) -> botd_harness::domain::ItemId {
        ids::item(self.thread_id, self.turn, native)
    }

    // Serialize updates with emission, including parallel tool calls.
    async fn observe(&self, update: impl FnOnce(&mut TurnObservation) -> bool) {
        let mut evidence = self.evidence.lock().await;
        if update(&mut evidence) {
            self.emit(HarnessEvent::CapabilitiesObserved {
                thread: self.thread_id,
                turn: self.turn,
                observation: evidence.clone(),
            })
            .await;
        }
    }

    async fn feature(&self, feature: ProviderFeature) {
        self.observe(|e| record(&mut e.provider, feature)).await;
    }

    async fn decision(&self, name: &str, decision: ToolDecision) {
        if let Some(kind) = catalog::kind_of(name) {
            self.observe(|e| record(&mut e.enforcement, (kind, decision)))
                .await;
        }
    }

    async fn tool_defs(&self) -> Result<(Vec<ToolDef>, Vec<McpTool>), Stop> {
        let settings = lock(&self.thread.settings).clone();
        let config = self.config();
        let mut defs = catalog::offered(&settings.tools, config.search.is_some());
        let mut remote = Vec::new();
        if let Some(endpoint) = &self.inner.launch.tools {
            let mut slot = self.inner.mcp.lock().await;
            if slot.is_none() {
                *slot = Some(
                    mcp::Mcp::connect(config.mcp_client.clone(), endpoint)
                        .await
                        .map_err(Stop::Failed)?,
                );
            }
            if let Some((_, tools)) = slot.as_ref() {
                for tool in tools {
                    defs.push(ToolDef {
                        name: format!("{}{}", mcp::PREFIX, tool.name),
                        description: tool.description.clone(),
                        parameters: tool.schema.clone(),
                    });
                }
                remote.clone_from(tools);
            }
        }
        Ok((defs, remote))
    }

    async fn drive(&self, prompt: String) -> Result<(), Stop> {
        let (defs, remote) = self.tool_defs().await?;
        self.observe(|e| {
            e.offered = Ok(defs
                .iter()
                .filter_map(|d| catalog::kind_of(&d.name))
                .collect());
            true
        })
        .await;
        let system = catalog::system_prompt(
            &defs,
            &self.inner.launch.cwd,
            self.inner.launch.trusted,
            &self.inner.launch.skills,
            &catalog::today(),
        );
        // The loop has the conversation to itself while the turn runs, and
        // gives it back before the turn's end is reported.
        let Some(mut conversation) = lock(&self.thread.conversation).take() else {
            return Err(Stop::Failed("the conversation is in use".to_owned()));
        };
        let ran = botd_loop::run_turn(
            &self.config().provider,
            &TurnHost { ctx: self, remote },
            &mut conversation,
            &system,
            &defs,
            prompt,
            &self.turn.to_string(),
            &self.active.cancel,
        )
        .await;
        *lock(&self.thread.conversation) = Some(conversation);
        ran
    }

    async fn report_reply(&self, step: usize, text: String, reasoning: String) {
        let done = Some(ItemOutcome {
            status: ClosedStatus::Completed,
            result: None,
        });
        if !reasoning.is_empty() {
            self.emit(HarnessEvent::Item {
                thread: self.thread_id,
                turn: self.turn,
                item: self.item_id(&format!("r{step}")),
                content: HarnessContent::Reasoning { text: reasoning },
                outcome: done.clone(),
            })
            .await;
        }
        if !text.is_empty() {
            self.emit(HarnessEvent::Item {
                thread: self.thread_id,
                turn: self.turn,
                item: self.item_id(&format!("a{step}")),
                content: HarnessContent::AssistantMessage { text },
                outcome: done,
            })
            .await;
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn call_tool(
        &self,
        step: usize,
        n: usize,
        call: &ToolCall,
        remote: &[McpTool],
    ) -> Result<(String, bool), Stop> {
        self.feature(ProviderFeature::ToolCall).await;
        let native = format!("t{step}-{n}");
        let item = self.item_id(&native);
        let settings = lock(&self.thread.settings).clone();
        let name = call.name.as_str();
        let input: Option<Value> = serde_json::from_str(&call.arguments)
            .ok()
            .filter(Value::is_object);
        let remote_name = name
            .strip_prefix(mcp::PREFIX)
            .filter(|n| remote.iter().any(|t| t.name == *n));
        let builtin_allowed = catalog::kind_of(name).is_some_and(|k| {
            settings.tools.contains(k) && (name != "search" || self.config().search.is_some())
        });
        let content = match (name, &input) {
            ("bash", Some(i)) => HarnessContent::Command {
                command: i
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            },
            ("edit" | "write", Some(i)) if builtin_allowed => {
                let path = files::path_of(i);
                let exists = files::resolve(&self.inner.launch.cwd, &path).exists();
                HarnessContent::FileChange {
                    files: vec![FileChange {
                        path,
                        change: if name == "write" && !exists {
                            FileChangeKind::Add
                        } else {
                            FileChangeKind::Modify
                        },
                    }],
                }
            }
            _ => HarnessContent::Tool {
                name: call.name.clone(),
                input: input.clone().unwrap_or_else(|| json!(call.arguments)),
            },
        };
        let is_command = matches!(content, HarnessContent::Command { .. });
        let is_file = matches!(content, HarnessContent::FileChange { .. });
        self.emit(HarnessEvent::Item {
            thread: self.thread_id,
            turn: self.turn,
            item,
            content: content.clone(),
            outcome: None,
        })
        .await;
        let close = |status, result| HarnessEvent::ItemClosed {
            thread: self.thread_id,
            turn: self.turn,
            item,
            outcome: ItemOutcome { status, result },
        };
        let refuse = |why: String| {
            (
                close(
                    ClosedStatus::Failed,
                    Some(ItemResult::Tool {
                        output: json!(why),
                        is_error: true,
                    }),
                ),
                why,
            )
        };
        let rejected = match &input {
            _ if !builtin_allowed && remote_name.is_none() => Some(format!(
                "There is no tool called `{name}` in this conversation."
            )),
            None => Some("The arguments were not a JSON object.".to_owned()),
            Some(_) => None,
        };
        if let Some(why) = rejected {
            if !builtin_allowed {
                self.decision(name, ToolDecision::Refused).await;
            }
            // A command or file item has no tool result to carry the reason.
            let (event, why) = if is_command || is_file {
                (close(ClosedStatus::Failed, None), why)
            } else {
                refuse(why)
            };
            self.emit(event).await;
            return Ok((why, true));
        }
        let input = input.unwrap_or_default();
        if needs_approval(settings.mode, name) {
            self.decision(name, ToolDecision::Asked).await;
            let allowed = self.ask_user(&native, name, &content, &input).await?;
            if !allowed {
                self.decision(name, ToolDecision::Refused).await;
                self.emit(close(ClosedStatus::Failed, None)).await;
                return Ok(("The user denied this tool call.".to_owned(), true));
            }
        }
        self.decision(name, ToolDecision::Allowed).await;
        let (text, is_error, exit_code, interrupted) =
            self.execute(name, remote_name, &input, item).await;
        // Whatever the tool brought back goes to the model and into the
        // conversation file, so no key or token goes with it.
        let text = self.inner.redactor.redact(&text).into_owned();
        let status = if interrupted {
            ClosedStatus::Interrupted
        } else if is_error {
            ClosedStatus::Failed
        } else {
            ClosedStatus::Completed
        };
        let result = if is_command {
            Some(ItemResult::Command {
                output: text.clone(),
                exit_code,
            })
        } else if is_file {
            None
        } else {
            Some(ItemResult::Tool {
                output: json!(text),
                is_error,
            })
        };
        self.emit(close(status, result)).await;
        if interrupted {
            return Err(Stop::Interrupted);
        }
        Ok((text, is_error))
    }

    /// Asks the user and waits for the answer. An interrupt withdraws it.
    async fn ask_user(
        &self,
        native: &str,
        name: &str,
        content: &HarnessContent,
        input: &Value,
    ) -> Result<bool, Stop> {
        let request = ids::request(self.thread_id, self.turn, native);
        let (answer, waiting) = tokio::sync::oneshot::channel();
        lock(&self.active.approvals).insert(request, answer);
        let (action, summary) = match content {
            HarnessContent::Command { command } => (ApprovalAction::Command, command.clone()),
            HarnessContent::FileChange { .. } => (
                ApprovalAction::FileChange,
                files::describe_change(&self.inner.launch.cwd, name, input),
            ),
            _ if name == "fetch" => (
                ApprovalAction::Tool,
                format!(
                    "fetch {}",
                    input.get("url").and_then(Value::as_str).unwrap_or_default()
                ),
            ),
            _ => (ApprovalAction::Tool, name.to_owned()),
        };
        self.emit(HarnessEvent::RequestOpened {
            thread: self.thread_id,
            turn: self.turn,
            request,
            details: RequestDetails::Approval {
                action,
                summary,
                options: vec![
                    RequestOption {
                        id: ALLOW.to_owned(),
                        label: "Allow once".to_owned(),
                        description: None,
                    },
                    RequestOption {
                        id: DENY.to_owned(),
                        label: "Deny".to_owned(),
                        description: None,
                    },
                ],
            },
        })
        .await;
        self.emit(HarnessEvent::Status(SessionStatus::Waiting))
            .await;
        let answered = tokio::select! {
            biased;
            () = self.active.cancel.cancelled() => None,
            answered = waiting => Some(answered.unwrap_or(false)),
        };
        lock(&self.active.approvals).remove(&request);
        let Some(allowed) = answered else {
            self.emit(HarnessEvent::RequestWithdrawn {
                thread: self.thread_id,
                turn: self.turn,
                request,
            })
            .await;
            self.interrupt_item(native).await;
            return Err(Stop::Interrupted);
        };
        self.emit(HarnessEvent::Status(SessionStatus::Running))
            .await;
        Ok(allowed)
    }

    async fn interrupt_item(&self, native: &str) {
        self.emit(HarnessEvent::ItemClosed {
            thread: self.thread_id,
            turn: self.turn,
            item: self.item_id(native),
            outcome: ItemOutcome {
                status: ClosedStatus::Interrupted,
                result: None,
            },
        })
        .await;
    }

    /// Runs a tool. Returns its text, whether that is an error, the exit
    /// code of a command, and whether an interrupt cut it short.
    #[allow(clippy::too_many_lines)]
    async fn execute(
        &self,
        name: &str,
        remote: Option<&str>,
        input: &Value,
        item: botd_harness::domain::ItemId,
    ) -> (String, bool, Option<i32>, bool) {
        let cwd = self.inner.launch.cwd.clone();
        let plain = |r: Result<String, String>| match r {
            Ok(text) => (text, false, None, false),
            Err(text) => (text, true, None, false),
        };
        if let Some(remote) = remote {
            let mut slot = self.inner.mcp.lock().await;
            let Some((mcp, _)) = slot.as_mut() else {
                return plain(Err("the tool endpoint is not connected".to_owned()));
            };
            let called = tokio::select! {
                biased;
                () = self.active.cancel.cancelled() => {
                    return ("Interrupted.".to_owned(), true, None, true);
                }
                called = mcp.call(remote, input.clone()) => called,
            };
            return match called {
                Ok((text, is_error)) => (text, is_error, None, false),
                Err(why) => plain(Err(why)),
            };
        }
        match name {
            "read" | "grep" | "find" | "ls" | "edit" | "write" => {
                let input = input.clone();
                let name = name.to_owned();
                let guard = self.config().guard.clone();
                let work =
                    tokio::task::spawn_blocking(move || files::call(&cwd, &guard, &name, &input));
                tokio::select! {
                    biased;
                    () = self.active.cancel.cancelled() => ("Interrupted.".to_owned(), true, None, true),
                    done = work => plain(done.unwrap_or_else(|e| Err(format!("the tool failed: {e}")))),
                }
            }
            "bash" => {
                let command = input
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let timeout = input
                    .get("timeout")
                    .and_then(Value::as_u64)
                    .filter(|s| *s > 0)
                    .map(Duration::from_secs);
                let tx = self.tx.clone();
                let redactor = self.inner.redactor.clone();
                let (thread, turn) = (self.thread_id, self.turn);
                let mut on_output = move |text: String| {
                    let tx = tx.clone();
                    let text = redactor.redact(&text).into_owned();
                    Box::pin(async move {
                        let _ = tx
                            .send(HarnessEvent::Delta(Delta {
                                thread,
                                turn,
                                item,
                                channel: DeltaChannel::CommandOutput,
                                text,
                            }))
                            .await;
                    }) as botd_harness::BoxFuture<'static, ()>
                };
                match self
                    .runner()
                    .shell(command, timeout, &self.active.cancel, &mut on_output)
                    .await
                {
                    Ok(ran) => {
                        let (text, is_error) = command::describe(&ran);
                        (text, is_error, ran.exit_code, ran.interrupted)
                    }
                    Err(why) => plain(Err(why)),
                }
            }
            "fetch" => {
                let url = input.get("url").and_then(Value::as_str).unwrap_or_default();
                tokio::select! {
                    biased;
                    () = self.active.cancel.cancelled() => ("Interrupted.".to_owned(), true, None, true),
                    fetched = self.config().fetcher.fetch(url) => plain(fetched),
                }
            }
            "search" => {
                let Some(script) = self.config().search.clone() else {
                    return plain(Err("no search script is configured".to_owned()));
                };
                let query = input
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let mut ignore =
                    |_: String| Box::pin(async {}) as botd_harness::BoxFuture<'static, ()>;
                let ran = self
                    .runner()
                    .run(
                        script,
                        vec![query.into()],
                        Some(Duration::from_secs(60)),
                        &self.active.cancel,
                        &mut ignore,
                    )
                    .await;
                match ran {
                    Ok(ran) => {
                        let (text, is_error) = command::describe(&ran);
                        (text, is_error, ran.exit_code, ran.interrupted)
                    }
                    Err(why) => plain(Err(why)),
                }
            }
            other => plain(Err(format!("There is no tool called `{other}`."))),
        }
    }

    fn runner(&self) -> Runner {
        Runner {
            ledger: Arc::clone(&self.config().ledger),
            env: self.config().tool_env.clone(),
            cwd: self.inner.launch.cwd.clone(),
            thread: self.thread_id,
        }
    }
}

/// Whether a tool call waits for the user in this permission mode.
/// `fetch` asks in `approval_required`: its address comes from the model,
/// which may have read it in a page, and what it fetches is sent to the model
/// too. `search` runs the user's own script and does not ask.
pub fn needs_approval(mode: PermissionMode, tool: &str) -> bool {
    matches!(
        (mode, catalog::kind_of(tool)),
        (
            PermissionMode::ApprovalRequired,
            Some(ToolKind::Edit | ToolKind::Shell)
        ) | (PermissionMode::AutoAcceptEdits, Some(ToolKind::Shell))
    ) || (mode == PermissionMode::ApprovalRequired && tool == "fetch")
}

/// Runs a turn to its end and reports it. Whatever stops the loop, the turn
/// is settled once: its commands are gone, its open requests withdrawn.
pub async fn run(ctx: TurnCtx, prompt: String) {
    ctx.emit(HarnessEvent::Status(SessionStatus::Running)).await;
    ctx.emit(HarnessEvent::TurnStarted {
        thread: ctx.thread_id,
        turn: ctx.turn,
    })
    .await;
    let outcome = match ctx.drive(prompt).await {
        Ok(()) => TurnOutcome::Completed,
        Err(Stop::Interrupted) => TurnOutcome::Interrupted,
        Err(Stop::Failed(message)) => TurnOutcome::Failed { message },
    };
    // The slot clears before the end is reported, so a turn the engine
    // starts on seeing the end finds it free.
    {
        lock(&ctx.active.steer).open = false;
        let mut slot = lock(&ctx.thread.active);
        if slot.as_ref().is_some_and(|a| Arc::ptr_eq(a, &ctx.active)) {
            *slot = None;
        }
    }
    ctx.emit(HarnessEvent::TurnEnded {
        thread: ctx.thread_id,
        turn: ctx.turn,
        outcome,
        disposition: ThreadDisposition::Reusable,
        prompt_dropped: false,
    })
    .await;
    ctx.emit(HarnessEvent::Status(SessionStatus::Ready)).await;
    let _ = ctx.active.done.send(true);
}

/// Asks the model for a summary of `history`, with no tools.
pub async fn summarize(
    inner: &Inner,
    model: &str,
    history: Vec<Message>,
) -> Result<String, String> {
    let mut messages = history;
    messages.push(Message::User {
        text: "Summarize the conversation above so that you can carry on from the summary alone. Keep the user's goals, decisions made, the files and commands that matter, what is done and what is left. Write the summary and nothing else.".to_owned(),
    });
    let system = catalog::system_prompt(&[], &inner.launch.cwd, false, &[], &catalog::today());
    let model = inner.config.model(model)?;
    let summary = inner
        .config
        .provider
        .complete(&model, &system, &messages)
        .await?;
    if summary.trim().is_empty() {
        return Err("the model gave no summary".to_owned());
    }
    Ok(summary)
}

/// The loop's callbacks, for one turn.
struct TurnHost<'a> {
    ctx: &'a TurnCtx,
    /// The tools of botd's tool endpoint offered this turn.
    remote: Vec<McpTool>,
}

impl Host for TurnHost<'_> {
    fn model(&self) -> Result<String, Stop> {
        let asked = lock(&self.ctx.thread.settings).model.clone();
        self.ctx.inner.config.model(&asked).map_err(Stop::Failed)
    }

    /// Takes the messages sent mid-turn. With `close` set, and none
    /// waiting, the loop takes no more: a message that comes later is
    /// declined and waits for the next turn.
    fn steered(&self, close: bool) -> Vec<String> {
        let mut steer = lock(&self.ctx.active.steer);
        let queue = std::mem::take(&mut steer.queue);
        if queue.is_empty() && close {
            steer.open = false;
        }
        queue
    }

    async fn event(&self, event: Event) {
        let ctx = self.ctx;
        match event {
            Event::Text { .. } | Event::Reasoning { .. } => {
                ctx.feature(ProviderFeature::Streaming).await;
            }
            Event::Usage(_) => ctx.feature(ProviderFeature::Usage).await,
            Event::Reply { .. } => {}
        }
        match event {
            Event::Text { step, text } => {
                let item = ctx.item_id(&format!("a{step}"));
                ctx.delta(item, DeltaChannel::AssistantText, text).await;
            }
            Event::Reasoning { step, text } => {
                let item = ctx.item_id(&format!("r{step}"));
                ctx.delta(item, DeltaChannel::Reasoning, text).await;
            }
            Event::Usage(used) => {
                ctx.emit(HarnessEvent::Usage {
                    thread: ctx.thread_id,
                    turn: ctx.turn,
                    usage: Usage {
                        input_tokens: used.input_tokens,
                        cache_read_tokens: used.cache_read_tokens,
                        cache_write_tokens: 0,
                        output_tokens: used.output_tokens,
                    },
                })
                .await;
            }
            Event::Reply {
                step,
                text,
                reasoning,
            } => ctx.report_reply(step, text, reasoning).await,
        }
    }

    async fn call_tool(
        &self,
        step: usize,
        n: usize,
        call: &ToolCall,
    ) -> Result<(String, bool), Stop> {
        self.ctx.call_tool(step, n, call, &self.remote).await
    }
}
