use crate::Json;

use super::{CompiledAdapter, TextContentMode};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Capabilities {
    pub(super) buffered: bool,
    pub(super) streaming: bool,
    pub(super) tools: bool,
    /// Measured, not advertised: false only when a probe found this route
    /// mishandles non-text content. Defaults true so an unprobed route is
    /// still tried — an absent measurement must not exclude anything, which
    /// is the mistake e17c9f4 removed.
    pub(super) vision: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            buffered: true,
            streaming: true,
            tools: true,
            vision: true,
        }
    }
}

pub(super) fn compile(value: &Json) -> Result<Capabilities, String> {
    let Some(value) = value.get("capabilities") else {
        return Ok(Capabilities::default());
    };
    let Some(fields) = value.as_object() else {
        return Err("adapter capabilities must be an object".to_string());
    };
    let flag = |name: &str| -> Result<bool, String> {
        match fields.get(name) {
            None => Ok(true),
            Some(Json::Bool(value)) => Ok(*value),
            Some(_) => Err(format!("adapter capabilities.{name} must be boolean")),
        }
    };
    Ok(Capabilities {
        buffered: flag("buffered")?,
        streaming: flag("streaming")?,
        tools: flag("tools")?,
        vision: flag("vision")?,
    })
}

impl CompiledAdapter {
    pub(crate) fn supports_buffered(&self) -> bool {
        self.capabilities.buffered
    }

    pub(crate) fn supports_streaming(&self) -> bool {
        self.capabilities.streaming
    }

    pub(crate) fn supports_tools(&self) -> bool {
        self.capabilities.tools
    }

    /// False only for a route measured to mishandle non-text content. Such a
    /// route must not receive an image: one bridge answered a stringified
    /// `[object Object],[object Object]` with a confident paragraph, which is
    /// the worst class in docs/gateway-reliability-invariant.md. A route that
    /// merely *rejects* the modality keeps this true, because an honest
    /// upstream rejection is the acceptable failure and drives failover.
    pub(crate) fn supports_vision(&self) -> bool {
        self.capabilities.vision
    }
}

/// True when this adapter collapses the conversation into one turn, which can
/// only carry text.
///
/// Unlike `flatten` this is never the default, so gating on it is safe: an
/// adapter only asks for transcript when its upstream was probed to accept a
/// single turn. Rendering drops a part it cannot express, so sending image
/// content here would quietly lose it and answer from what remained.
pub(crate) fn collapses_to_text(adapter: &CompiledAdapter) -> bool {
    matches!(adapter.request.text_content, TextContentMode::Transcript)
}

/// True when any content part is not text.
///
/// One traversal and one classifier behind this and `request_modalities`: a
/// part the capability gate sees but the bridge misses would be uploaded to a
/// route the gateway just told the client could not read it.
pub(crate) fn request_has_non_text_parts(body: &Json) -> bool {
    !crate::request_modalities(body).is_empty()
}

/// True when a request exposes tools or carries tool-call history. These are
/// exact protocol fields, so an adapter that has not implemented the target
/// provider's function-call representation must be skipped before submission.
pub(crate) fn request_uses_tools(body: &Json) -> bool {
    if body
        .get("tools")
        .and_then(Json::as_array)
        .is_some_and(|tools| !tools.is_empty())
    {
        return true;
    }
    if body
        .get("messages")
        .and_then(Json::as_array)
        .is_some_and(|messages| {
            messages.iter().any(|message| {
                matches!(
                    message.get("role").and_then(Json::as_str),
                    Some("tool" | "function")
                ) || message.get("tool_call_id").is_some()
                    || message.get("function_call").is_some()
                    || message
                        .get("tool_calls")
                        .and_then(Json::as_array)
                        .is_some_and(|calls| !calls.is_empty())
            })
        })
    {
        return true;
    }
    body.get("input")
        .and_then(Json::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                matches!(
                    item.get("type").and_then(Json::as_str),
                    Some(
                        "function_call"
                            | "function_call_output"
                            | "custom_tool_call"
                            | "custom_tool_call_output"
                    )
                )
            })
        })
}
