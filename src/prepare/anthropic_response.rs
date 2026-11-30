//! Anthropic message JSON -> OpenAI chat.completion translation, so OpenAI
//! clients on Anthropic routes keep tool calls and finish semantics.

use crate::*;

/// True for an Anthropic assistant message body (`content` block array with
/// an assistant role or message type).
pub(crate) fn is_anthropic_message(value: &Json) -> bool {
    value.get("content").and_then(Json::as_array).is_some()
        && (value.get("role").and_then(Json::as_str) == Some("assistant")
            || value.get("type").and_then(Json::as_str) == Some("message"))
}

/// Convert an Anthropic message into the OpenAI chat.completion shape the
/// shared normalizer extracts from (choices, usage, finish_reason).
pub(crate) fn to_chat_completion(message: &Json, fallback_model: &str) -> Json {
    let mut content = String::new();
    let mut tool_calls = Vec::new();
    if let Some(blocks) = message.get("content").and_then(Json::as_array) {
        for block in blocks {
            match block.get("type").and_then(Json::as_str) {
                Some("text") => {
                    content.push_str(block.get("text").and_then(Json::as_str).unwrap_or_default())
                }
                Some("tool_use") => tool_calls.push(object([
                    (
                        "id",
                        block.get("id").cloned().unwrap_or_else(|| Json::string("")),
                    ),
                    ("type", Json::string("function")),
                    (
                        "function",
                        object([
                            (
                                "name",
                                block
                                    .get("name")
                                    .cloned()
                                    .unwrap_or_else(|| Json::string("")),
                            ),
                            (
                                "arguments",
                                Json::string(
                                    block.get("input").cloned().unwrap_or(Json::Null).encode(),
                                ),
                            ),
                        ]),
                    ),
                ])),
                _ => {}
            }
        }
    }
    let finish_reason = finish_reason(message.get("stop_reason").and_then(Json::as_str));
    let mut assistant = vec![
        ("role", Json::string("assistant")),
        (
            "content",
            if content.is_empty() && !tool_calls.is_empty() {
                Json::Null
            } else {
                Json::string(content)
            },
        ),
    ];
    if !tool_calls.is_empty() {
        assistant.push(("tool_calls", Json::Array(tool_calls)));
    }
    object([
        (
            "modelVersion",
            message
                .get("model")
                .cloned()
                .unwrap_or_else(|| Json::string(fallback_model)),
        ),
        (
            "choices",
            Json::Array(vec![object([
                ("index", Json::number(0)),
                ("message", object(assistant)),
                ("finish_reason", Json::string(finish_reason)),
            ])]),
        ),
        ("usage", openai_usage(message.get("usage"))),
    ])
}

/// stop_reason -> OpenAI finish_reason. tool_use must surface as tool_calls.
pub(crate) fn finish_reason(stop_reason: Option<&str>) -> &'static str {
    match stop_reason {
        Some("max_tokens") => "length",
        Some("tool_use") => "tool_calls",
        Some("refusal") => "content_filter",
        _ => "stop",
    }
}

/// Anthropic reports uncached input alone with cache reads and writes as
/// separate fields; OpenAI usage expects a total with the cached subset in
/// prompt_tokens_details.
pub(crate) fn openai_usage(usage: Option<&Json>) -> Json {
    let usage = usage.unwrap_or(&Json::Null);
    let field = |name: &str| usage.get(name).and_then(Json::as_u64).unwrap_or(0);
    let cache_read = field("cache_read_input_tokens");
    let cache_creation = field("cache_creation_input_tokens");
    let input = field("input_tokens")
        .saturating_add(cache_read)
        .saturating_add(cache_creation);
    let output = field("output_tokens");
    let mut fields = vec![
        ("prompt_tokens", Json::number(input)),
        ("completion_tokens", Json::number(output)),
        ("total_tokens", Json::number(input.saturating_add(output))),
    ];
    if cache_read > 0 {
        fields.push((
            "prompt_tokens_details",
            object([("cached_tokens", Json::number(cache_read))]),
        ));
    }
    object(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(body: &str) -> Json {
        Json::parse(body.as_bytes()).unwrap()
    }

    #[test]
    fn tool_use_becomes_tool_calls_with_stringified_arguments() {
        let parsed = message(
            r#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-test","content":[{"type":"text","text":"checking"},{"type":"tool_use","id":"call_1","name":"lookup","input":{"q":"x"}}],"stop_reason":"tool_use","usage":{"input_tokens":10,"output_tokens":2}}"#,
        );
        assert!(is_anthropic_message(&parsed));
        let converted = to_chat_completion(&parsed, "fallback");
        let choice = &converted.get("choices").and_then(Json::as_array).unwrap()[0];
        assert_eq!(
            choice.get("finish_reason").and_then(Json::as_str),
            Some("tool_calls")
        );
        let tool = &choice
            .get("message")
            .unwrap()
            .get("tool_calls")
            .and_then(Json::as_array)
            .unwrap()[0];
        assert_eq!(
            tool.get("function")
                .unwrap()
                .get("arguments")
                .and_then(Json::as_str),
            Some("{\"q\":\"x\"}")
        );
        assert_eq!(
            converted.get("modelVersion").and_then(Json::as_str),
            Some("claude-test")
        );
    }

    #[test]
    fn stop_reasons_map_to_openai_finish_reasons() {
        for (anthropic, openai) in [
            ("end_turn", "stop"),
            ("stop_sequence", "stop"),
            ("max_tokens", "length"),
            ("tool_use", "tool_calls"),
        ] {
            let parsed = message(&format!(
                r#"{{"role":"assistant","content":[{{"type":"text","text":"done"}}],"stop_reason":"{anthropic}"}}"#
            ));
            let converted = to_chat_completion(&parsed, "m");
            let choice = &converted.get("choices").and_then(Json::as_array).unwrap()[0];
            assert_eq!(
                choice.get("finish_reason").and_then(Json::as_str),
                Some(openai)
            );
        }
    }

    #[test]
    fn cache_usage_folds_into_prompt_tokens() {
        let parsed = message(
            r#"{"role":"assistant","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":100,"cache_read_input_tokens":80,"cache_creation_input_tokens":5,"output_tokens":7}}"#,
        );
        let usage = to_chat_completion(&parsed, "m")
            .get("usage")
            .unwrap()
            .clone();
        assert_eq!(usage.get("prompt_tokens").and_then(Json::as_u64), Some(185));
        assert_eq!(
            usage.get("completion_tokens").and_then(Json::as_u64),
            Some(7)
        );
        assert_eq!(
            usage
                .get("prompt_tokens_details")
                .unwrap()
                .get("cached_tokens")
                .and_then(Json::as_u64),
            Some(80)
        );
    }

    #[test]
    fn error_bodies_are_not_messages() {
        let parsed = message(r#"{"type":"error","error":{"type":"api_error","message":"x"}}"#);
        assert!(!is_anthropic_message(&parsed));
    }
}
