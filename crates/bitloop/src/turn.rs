//! One turn of the loop: ask the model, have the host run the tools it
//! calls, ask again, until it answers without a tool call or the turn is
//! interrupted.

use std::future::Future;

use futures_util::StreamExt as _;
use tokio_util::sync::CancellationToken;

use crate::conversation::{Body, Conversation, Message, ToolCall};
use crate::provider::Provider;
use crate::wire::{self, Accumulator, Piece, Reply, ToolDef, Usage};

/// The most model calls one turn makes, so a loop that never settles stops.
pub const MAX_STEPS: usize = 200;

/// Why a turn ended before the model was done.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Stop {
    /// The cancel token fired, or a tool reported it was cut short.
    Interrupted,
    Failed(String),
}

/// What a turn does, as it does it. `step` counts the model calls of the
/// turn from 1.
#[derive(Clone, PartialEq, Debug)]
pub enum Event {
    /// A piece of the answer's text as it streams.
    Text { step: usize, text: String },
    /// A piece of the model's reasoning as it streams.
    Reasoning { step: usize, text: String },
    /// The turn's token counts so far, after each model call that gave them.
    Usage(Usage),
    /// A model call's whole reply, once it is in the conversation. Its
    /// tool calls follow, each through [`Host::call_tool`].
    Reply {
        step: usize,
        text: String,
        reasoning: String,
    },
}

/// What the program running a turn provides.
pub trait Host: Sync {
    /// The model to call. Read at every step, so a change applies at once.
    /// `Err` ends the turn before the call is made.
    fn model(&self) -> Result<String, Stop>;

    /// Messages the user sent while the turn ran, which join the
    /// conversation before the next model call. `close` is set when the
    /// loop is about to stop: with none waiting, the host should take no
    /// more for this turn.
    fn steered(&self, close: bool) -> Vec<String>;

    /// Sees what the turn does.
    fn event(&self, event: Event) -> impl Future<Output = ()> + Send;

    /// Runs the `n`th tool call of model call `step` and gives its text and
    /// whether that is an error. A tool name the host does not offer is the
    /// host's to answer. `Err` ends the turn; the calls not yet answered get
    /// an answer that says so.
    fn call_tool(
        &self,
        step: usize,
        n: usize,
        call: &ToolCall,
    ) -> impl Future<Output = Result<(String, bool), Stop>> + Send;
}

/// Runs one turn of `conversation`: marks turn `turn` in it, adds `prompt`,
/// and loops until the model answers without a tool call, `cancel` fires, or
/// [`MAX_STEPS`] model calls have been made. Every entry is on disk before
/// the loop acts on it.
#[allow(clippy::too_many_arguments)]
pub async fn run_turn<H: Host>(
    provider: &Provider,
    host: &H,
    conversation: &mut Conversation,
    system: &str,
    tools: &[ToolDef],
    prompt: String,
    turn: &str,
    cancel: &CancellationToken,
) -> Result<(), Stop> {
    conversation.begin_turn(turn).map_err(|e| unwritable(&e))?;
    append(conversation, Message::User { text: prompt })?;
    let mut usage = Usage::default();
    for step in 1..=MAX_STEPS {
        if cancel.is_cancelled() {
            return Err(Stop::Interrupted);
        }
        let history = conversation.context();
        let model = host.model()?;
        let reply = ask(
            provider, host, cancel, step, &model, system, &history, tools,
        )
        .await?;
        if let Some(used) = reply.usage {
            usage += used;
            host.event(Event::Usage(usage)).await;
        }
        append(
            conversation,
            Message::Assistant {
                text: reply.text.clone(),
                reasoning: reply.reasoning.clone(),
                tool_calls: reply.tool_calls.clone(),
            },
        )?;
        host.event(Event::Reply {
            step,
            text: reply.text.clone(),
            reasoning: reply.reasoning.clone(),
        })
        .await;
        if reply.tool_calls.is_empty() {
            if take_steered(conversation, host, true)? {
                continue;
            }
            return Ok(());
        }
        let mut calls = reply.tool_calls.iter().enumerate();
        while let Some((n, call)) = calls.next() {
            let outcome = if cancel.is_cancelled() {
                Err(Stop::Interrupted)
            } else {
                host.call_tool(step, n, call).await
            };
            match outcome {
                Ok((content, is_error)) => append(
                    conversation,
                    Message::Tool {
                        call_id: call.id.clone(),
                        name: call.name.clone(),
                        content,
                        is_error,
                    },
                )?,
                Err(stop) => {
                    // Every call the model made gets an answer, so the
                    // conversation stays valid for the next turn.
                    for call in std::iter::once(call).chain(calls.map(|(_, c)| c)) {
                        append(
                            conversation,
                            Message::Tool {
                                call_id: call.id.clone(),
                                name: call.name.clone(),
                                content: "The turn was interrupted before this call ran."
                                    .to_owned(),
                                is_error: true,
                            },
                        )?;
                    }
                    return Err(stop);
                }
            }
        }
        take_steered(conversation, host, false)?;
    }
    Err(Stop::Failed(format!(
        "stopped after {MAX_STEPS} model calls in one turn"
    )))
}

fn unwritable(e: &crate::conversation::Error) -> Stop {
    Stop::Failed(format!("the conversation file could not be written: {e}"))
}

fn append(conversation: &mut Conversation, message: Message) -> Result<(), Stop> {
    conversation
        .append(Body::Message { message })
        .map(drop)
        .map_err(|e| unwritable(&e))
}

/// Adds the messages sent mid-turn to the conversation. Whether there were
/// any.
fn take_steered(
    conversation: &mut Conversation,
    host: &impl Host,
    close: bool,
) -> Result<bool, Stop> {
    let queue = host.steered(close);
    let any = !queue.is_empty();
    for text in queue {
        append(conversation, Message::User { text })?;
    }
    Ok(any)
}

/// One model call, streamed. Pieces of the reply go to the host as they
/// come.
#[allow(clippy::too_many_arguments)]
async fn ask(
    provider: &Provider,
    host: &impl Host,
    cancel: &CancellationToken,
    step: usize,
    model: &str,
    system: &str,
    history: &[Message],
    tools: &[ToolDef],
) -> Result<Reply, Stop> {
    let body = wire::request_body(provider.api(), model, system, history, tools, true);
    let response = provider.send(&body, cancel).await?;
    let mut stream = response.bytes_stream();
    let mut acc = Accumulator::default();
    loop {
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Stop::Interrupted),
            next = stream.next() => next,
        };
        match next {
            None => {
                deltas(host, step, acc.end()).await;
                break;
            }
            Some(Err(e)) => {
                return Err(Stop::Failed(format!(
                    "the connection to the model broke: {}",
                    e.without_url()
                )));
            }
            Some(Ok(bytes)) => deltas(host, step, acc.feed(&bytes)).await,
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

async fn deltas(host: &impl Host, step: usize, pieces: Vec<Piece>) {
    for piece in pieces {
        host.event(match piece {
            Piece::Text(text) => Event::Text { step, text },
            Piece::Reasoning(text) => Event::Reasoning { step, text },
        })
        .await;
    }
}
