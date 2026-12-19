//! Bitloop, botd's agent loop as a library.
//!
//! The loop sends a conversation to a model's chat completions API with the
//! caller's key, streams the reply, has the caller run the tools the model
//! calls, and loops until the model answers without a tool call or the turn
//! is interrupted. It is modeled on pi's: one small loop, a handful of
//! tools, and nothing hidden.
//!
//! Bitloop knows nothing of botd. The program that links it implements
//! [`Host`] to pick the model, run tools and see what the turn does, and
//! keeps each conversation as a [`Conversation`] file.

pub mod conversation;
mod models;
mod provider;
mod turn;
pub mod wire;

pub use conversation::{Conversation, Message, ToolCall};
pub use models::Model;
pub use provider::{Api, Key, Provider};
pub use turn::{Event, Host, MAX_STEPS, Stop, run_turn};
pub use wire::{ToolDef, Usage};
