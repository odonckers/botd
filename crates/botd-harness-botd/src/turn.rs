//! One turn of the loop: ask the model, run the tools it calls, ask again,
//! until it answers without a tool call or the turn is interrupted.

use std::sync::Arc;
use std::time::Duration;

use botd_harness::domain::{
    ApprovalAction, ClosedStatus, Delta, DeltaChannel, FileChange, FileChangeKind, HarnessContent,
    ItemOutcome, ItemResult, PermissionMode, RequestDetails, RequestOption, ThreadId, ToolKind,
    TurnId, TurnOutcome, Usage,
};
use botd_harness::{HarnessEvent, SessionStatus, ThreadDisposition, ids};
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::catalog;
use crate::conversation::{Body, Message, ToolCall};
use crate::driver::Config;
use crate::files;
use crate::mcp::{self, McpTool};
use crate::run::{self, Runner};
use crate::session::{Active, Inner, ThreadState, lock};
use crate::wire::{self, Accumulator, Piece, Reply, ToolDef};

/// The ids of the two options of an approval.
pub const ALLOW: &str = "allow";
pub const DENY: &str = "deny";

/// The most model calls one turn makes, so a loop that never settles stops.
const MAX_STEPS: usize = 200;
/// How many times a call is repeated when the server is busy.
const RETRIES: u32 = 2;

/// Why a step ended the turn early.
enum Stop {
    Interrupted,
    Failed(String),
}

pub struct TurnCtx {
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

    fn cancelled(&self) -> bool {
        self.active.cancel.is_cancelled()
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

    fn append(&self, body: Body) -> Result<(), Stop> {
        lock(&self.thread.conversation)
            .append(body)
            .map(drop)
            .map_err(|e| Stop::Failed(format!("the conversation file could not be written: {e}")))
    }

    fn append_message(&self, message: Message) -> Result<(), Stop> {
        self.append(Body::Message { message })
    }

    /// Takes the messages sent mid-turn into the conversation. With `close`
    /// set, and none waiting, the loop takes no more: a message that comes
    /// later is declined and waits for the next turn.
    fn take_steered(&self, close: bool) -> Result<bool, Stop> {
        let mut steer = lock(&self.active.steer);
        let queue = std::mem::take(&mut steer.queue);
        if queue.is_empty() && close {
            steer.open = false;
        }
        drop(steer);
        let any = !queue.is_empty();
        for text in queue {
            self.append_message(Message::User { text })?;
        }
        Ok(any)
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
        let system = catalog::system_prompt(
            &defs,
            &self.inner.launch.cwd,
            self.inner.launch.trusted,
            &self.inner.launch.skills,
            &catalog::today(),
        );
        lock(&self.thread.conversation)
            .begin_turn(self.turn)
            .map_err(|e| {
                Stop::Failed(format!("the conversation file could not be written: {e}"))
            })?;
        self.append_message(Message::User { text: prompt })?;
        let mut usage = Usage::default();
        for step in 1..=MAX_STEPS {
            if self.cancelled() {
                return Err(Stop::Interrupted);
            }
            let history = lock(&self.thread.conversation).context();
            let model = lock(&self.thread.settings).model.clone();
            let reply = self.ask(step, &model, &system, &history, &defs).await?;
            if let Some(used) = reply.usage {
                usage.input_tokens += used.input_tokens;
                usage.cache_read_tokens += used.cache_read_tokens;
                usage.output_tokens += used.output_tokens;
                self.emit(HarnessEvent::Usage {
                    thread: self.thread_id,
                    turn: self.turn,
                    usage,
                })
                .await;
            }
            self.append_message(Message::Assistant {
                text: reply.text.clone(),
                reasoning: reply.reasoning.clone(),
                tool_calls: reply.tool_calls.clone(),
            })?;
            self.report_reply(step, &reply).await;
            if reply.tool_calls.is_empty() {
                if self.take_steered(true)? {
                    continue;
                }
                return Ok(());
            }
            let mut calls = reply.tool_calls.iter().enumerate();
            while let Some((n, call)) = calls.next() {
                let outcome = if self.cancelled() {
                    Err(Stop::Interrupted)
                } else {
                    self.call_tool(step, n, call, &remote).await
                };
                match outcome {
                    Ok((content, is_error)) => self.append_message(Message::Tool {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        content,
                        is_error,
                    })?,
                    Err(stop) => {
                        // Every call the model made gets an answer, so the
                        // conversation stays valid for the next turn.
                        for call in std::iter::once(call).chain(calls.map(|(_, c)| c)) {
                            self.append_message(Message::Tool {
                                call_id: call.id.clone(),
                                name: call.name.clone(),
                                content: "The turn was interrupted before this call ran."
                                    .to_owned(),
                                is_error: true,
                            })?;
                        }
                        return Err(stop);
                    }
                }
            }
            self.take_steered(false)?;
        }
        Err(Stop::Failed(format!(
            "stopped after {MAX_STEPS} model calls in one turn"
        )))
    }

    async fn report_reply(&self, step: usize, reply: &Reply) {
        let done = Some(ItemOutcome {
            status: ClosedStatus::Completed,
            result: None,
        });
        if !reply.reasoning.is_empty() {
            self.emit(HarnessEvent::Item {
                thread: self.thread_id,
                turn: self.turn,
                item: self.item_id(&format!("r{step}")),
                content: HarnessContent::Reasoning {
                    text: reply.reasoning.clone(),
                },
                outcome: done.clone(),
            })
            .await;
        }
        if !reply.text.is_empty() {
            self.emit(HarnessEvent::Item {
                thread: self.thread_id,
                turn: self.turn,
                item: self.item_id(&format!("a{step}")),
                content: HarnessContent::AssistantMessage {
                    text: reply.text.clone(),
                },
                outcome: done,
            })
            .await;
        }
    }

    /// One model call, streamed. Pieces of the reply go out as deltas.
    async fn ask(
        &self,
        step: usize,
        model: &str,
        system: &str,
        history: &[Message],
        defs: &[ToolDef],
    ) -> Result<Reply, Stop> {
        let config = self.config();
        let model = config.model(model).map_err(Stop::Failed)?;
        let body = wire::request_body(config.api, model, system, history, defs, true);
        let response = self.send(&body).await?;
        let mut stream = response.bytes_stream();
        let mut acc = Accumulator::default();
        let (text_item, thinking_item) = (
            self.item_id(&format!("a{step}")),
            self.item_id(&format!("r{step}")),
        );
        loop {
            let next = tokio::select! {
                biased;
                () = self.active.cancel.cancelled() => return Err(Stop::Interrupted),
                next = stream.next() => next,
            };
            match next {
                None => {
                    self.deltas(acc.end(), text_item, thinking_item).await;
                    break;
                }
                Some(Err(e)) => {
                    return Err(Stop::Failed(format!(
                        "the connection to the model broke: {}",
                        e.without_url()
                    )));
                }
                Some(Ok(bytes)) => {
                    self.deltas(acc.feed(&bytes), text_item, thinking_item)
                        .await;
                }
            }
        }
        let complete = acc.is_complete();
        let reply = acc.finish();
        if let Some(error) = &reply.error {
            return Err(Stop::Failed(format!("the model's API reported: {error}")));
        }
        if !complete {
            // Taking a cut stream as the whole answer would run half a
            // tool call, or end the turn on half a sentence.
            return Err(Stop::Failed(
                "the server closed the stream before the model finished its answer".to_owned(),
            ));
        }
        Ok(reply)
    }

    async fn deltas(
        &self,
        pieces: Vec<Piece>,
        text_item: botd_harness::domain::ItemId,
        thinking_item: botd_harness::domain::ItemId,
    ) {
        for piece in pieces {
            match piece {
                Piece::Text(t) => self.delta(text_item, DeltaChannel::AssistantText, t).await,
                Piece::Reasoning(t) => {
                    self.delta(thinking_item, DeltaChannel::Reasoning, t).await;
                }
            }
        }
    }

    /// Sends the request, repeating it a couple of times when the server is
    /// busy. Gives the server's own words when it refuses.
    async fn send(&self, body: &Value) -> Result<reqwest::Response, Stop> {
        let config = self.config();
        let mut attempt = 0;
        loop {
            let request = config
                .post("chat/completions")
                .map_err(Stop::Failed)?
                .json(body);
            let sent = tokio::select! {
                biased;
                () = self.active.cancel.cancelled() => return Err(Stop::Interrupted),
                sent = request.send() => sent,
            };
            let retry = match sent {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => {
                    let status = response.status();
                    if matches!(status.as_u16(), 429 | 502 | 503 | 504) && attempt < RETRIES {
                        true
                    } else {
                        return Err(Stop::Failed(refusal(
                            status,
                            &response.text().await.unwrap_or_default(),
                        )));
                    }
                }
                Err(e) if attempt < RETRIES && (e.is_connect() || e.is_timeout()) => true,
                Err(e) => {
                    return Err(Stop::Failed(format!(
                        "the model's API at {} did not answer: {}",
                        config.base_url,
                        e.without_url()
                    )));
                }
            };
            debug_assert!(retry);
            attempt += 1;
            tokio::select! {
                biased;
                () = self.active.cancel.cancelled() => return Err(Stop::Interrupted),
                () = tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 2)) => {}
            }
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
            let allowed = self.ask_user(&native, name, &content, &input).await?;
            if !allowed {
                self.emit(close(ClosedStatus::Failed, None)).await;
                return Ok(("The user denied this tool call.".to_owned(), true));
            }
        }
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
                        let (text, is_error) = run::describe(&ran);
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
                        let (text, is_error) = run::describe(&ran);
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

/// The server's own words for a refusal, or the status when it gave none.
fn refusal(status: reqwest::StatusCode, body: &str) -> String {
    let message = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        let error = v.get("error").unwrap_or(&v);
        error
            .get("message")
            .or_else(|| v.get("message"))
            .or_else(|| v.get("detail"))
            .map(|m| m.as_str().map_or_else(|| m.to_string(), str::to_owned))
    });
    let message = message.unwrap_or_else(|| body.chars().take(300).collect());
    let hint = if matches!(status.as_u16(), 401 | 403) {
        ". Check the profile's API key"
    } else {
        ""
    };
    format!(
        "the model's API answered {status}: {}{hint}",
        message.trim()
    )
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
    let body = wire::request_body(inner.config.api, model, &system, &messages, &[], false);
    let response = inner
        .config
        .post("chat/completions")?
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            format!(
                "the model's API at {} did not answer: {}",
                inner.config.base_url,
                e.without_url()
            )
        })?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|e| e.without_url().to_string())?;
    if !status.is_success() {
        return Err(refusal(status, &text));
    }
    let parsed: Value =
        serde_json::from_str(&text).map_err(|e| format!("unreadable reply: {e}"))?;
    wire::text_of_completion(&parsed)
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| "the model gave no summary".to_owned())
}
