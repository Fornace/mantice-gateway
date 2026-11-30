//! Anthropic `/v1/messages` <-> OpenAI chat translation, so Anthropic-SDK clients
//! can use OpenAI-compatible backends with full tool-calling.
//!
//! Request: Anthropic -> OpenAI chat.
//! Response: OpenAI chat.completion -> Anthropic message / SSE (with `tool_use`).

use crate::*;

mod request;
mod response;
mod stream;

pub use request::anthropic_to_openai_chat;
pub(crate) use request::*;
pub(crate) use response::*;
pub(crate) use stream::*;

#[cfg(test)]
mod tests;
