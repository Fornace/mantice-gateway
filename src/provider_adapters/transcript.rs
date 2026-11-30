//! Collapse a chat conversation into a single user turn.
//!
//! Some upstreams behind an OpenAI-shaped facade only really accept one turn.
//! The Cursor bridge is the case this was written for: probed directly, a
//! single-turn request answers normally while **any** multi-turn request comes
//! back as a connect-rpc `internal` error — and because that bridge reports the
//! error as HTTP 200 with the text as the completion, the failure looks like a
//! successful answer to everything downstream.
//!
//! Rendering the same conversation as one labelled transcript makes it work.
//! Verified against the live route: asked its name through a collapsed
//! transcript, cursor-grok-4.6 answered from the embedded history correctly.
//!
//! This is a lossy shape and it is opt-in per adapter for that reason. Roles
//! become labels, so the upstream can no longer distinguish a real prior
//! assistant turn from text quoting one, and structured tool calling is gone —
//! which is why adapters that need this mode also declare `tools: false`. It
//! buys one thing: a route that would otherwise have to be excluded entirely
//! can still serve ordinary multi-turn text.

use super::*;

/// Label for a message, or `None` for roles that carry no useful text.
fn label(role: Option<&str>) -> Option<&'static str> {
    match role {
        Some("system") | Some("developer") => Some("System"),
        Some("user") => Some("User"),
        Some("assistant") => Some("Assistant"),
        Some("tool") => Some("Tool result"),
        _ => None,
    }
}

/// Render one message as `Label: text`, including a compact rendering of any
/// tool calls it carries so the transcript still shows what the assistant did.
fn render(message: &Json) -> Option<String> {
    let label = label(message.get("role").and_then(Json::as_str))?;
    let mut text = message
        .get("content")
        .and_then(textual_content)
        .unwrap_or_default();
    if let Some(calls) = message.get("tool_calls").and_then(Json::as_array) {
        for call in calls {
            let name = call
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Json::as_str)
                .unwrap_or("tool");
            let arguments = call
                .get("function")
                .and_then(|function| function.get("arguments"))
                .and_then(Json::as_str)
                .unwrap_or("");
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("[called {name}({arguments})]"));
        }
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("{label}: {trimmed}"))
}

/// Replace `messages` with a single user turn holding the whole conversation.
///
/// Returns false and leaves the body alone when there is nothing to collapse,
/// so a request that is already one turn is never rewritten.
pub(super) fn collapse(body: &mut Json) -> bool {
    let Some(Json::Array(messages)) = body.get("messages") else {
        return false;
    };
    if messages.len() < 2 {
        return false;
    }
    let rendered: Vec<String> = messages.iter().filter_map(render).collect();
    if rendered.is_empty() {
        return false;
    }
    // The trailing cue marks where the answer belongs. Measured against the live
    // cursor route, it is not load-bearing: both forms answered the question
    // correctly, and omitting it did not make the upstream invent another turn.
    // It is kept because it made the answer more direct ("Francesco." rather
    // than "Your name is Francesco."), which is a weaker reason than a
    // correctness one, so do not treat it as a fix for anything.
    let transcript = format!("{}\n\nAssistant:", rendered.join("\n\n"));
    let Some(slot) = body.get_mut("messages") else {
        return false;
    };
    *slot = Json::Array(vec![object([
        ("role", Json::string("user")),
        ("content", Json::string(transcript)),
    ])]);
    true
}
