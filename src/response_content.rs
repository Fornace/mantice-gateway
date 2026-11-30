//! Semantic output evidence shared by buffered and streaming admission.
use crate::Json;

pub fn length_is_measured(value: &Json) -> bool {
    let value = value.get("response").unwrap_or(value);
    has_generated_output(value)
        || value.get("usageMetadata").is_some_and(|usage| {
            ["candidatesTokenCount", "thoughtsTokenCount"]
                .iter()
                .any(|key| usage.get(key).and_then(Json::as_u64).unwrap_or(0) > 0)
        })
        || value.get("usage").is_some_and(|usage| {
            ["output_tokens", "completion_tokens"]
                .iter()
                .any(|key| usage.get(key).and_then(Json::as_u64).unwrap_or(0) > 0)
        })
}

pub fn has_generated_output(value: &Json) -> bool {
    let value = value.get("response").unwrap_or(value);
    for key in [
        "text",
        "output_text",
        "refusal",
        "thinking",
        "reasoning_content",
        "reasoning",
        "delta",
    ] {
        if value
            .get(key)
            .and_then(Json::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            return true;
        }
    }
    if value
        .get("tool_calls")
        .and_then(Json::as_array)
        .is_some_and(|v| !v.is_empty())
        || value.get("function_call").is_some_and(|v| v != &Json::Null)
    {
        return true;
    }
    let kind = value.get("type").and_then(Json::as_str).unwrap_or("");
    if matches!(
        kind,
        "tool_use" | "server_tool_use" | "function_call" | "custom_tool_call"
    ) || kind.ends_with("_call")
    {
        return true;
    }
    for key in ["message", "delta", "item", "part"] {
        if value.get(key).is_some_and(has_generated_output) {
            return true;
        }
    }
    for key in ["choices", "output", "content", "summary"] {
        if let Some(parts) = value.get(key).and_then(Json::as_array) {
            if parts.iter().any(has_generated_output) {
                return true;
            }
        }
        if value
            .get(key)
            .and_then(Json::as_str)
            .is_some_and(|s| !s.trim().is_empty())
        {
            return true;
        }
    }
    false
}

pub fn has_server_tools(body: &[u8]) -> bool {
    Json::parse(body).ok().is_some_and(|v| {
        v.get("web_search_options")
            .is_some_and(|v| v != &Json::Null)
            || v.get("tools")
                .and_then(Json::as_array)
                .is_some_and(|tools| {
                    tools.iter().any(|tool| {
                        !matches!(
                            tool.get("type").and_then(Json::as_str),
                            Some("function" | "custom")
                        ) && !(tool.get("type").is_none()
                            && tool.get("name").and_then(Json::as_str).is_some()
                            && tool.get("input_schema").is_some())
                    })
                })
    })
}

#[cfg(test)]
mod tests;
