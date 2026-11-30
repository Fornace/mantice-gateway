use super::*;

fn calls(arguments: &str) -> Json {
    Json::Array(vec![object([
        ("id", Json::string("call_verified")),
        (
            "function",
            object([
                ("name", Json::string("lookup")),
                ("arguments", Json::string(arguments)),
            ]),
        ),
    ])])
}

#[test]
fn failures_never_become_anthropic_success() {
    for finish in ["error", "content_filter", "unexpected"] {
        let message = anthropic_message("id", "model", "partial", None, None, finish);
        assert_eq!(message.get("type").and_then(Json::as_str), Some("error"));
        assert!(message.get("stop_reason").is_none());
        let stream = anthropic_stream("id", "model", "partial", None, None, finish);
        assert!(stream.starts_with("event: error\n"));
        assert!(!stream.contains("message_stop"));
        assert!(!stream.contains("end_turn"));
    }
}

#[test]
fn length_keeps_actual_text_without_fabricating_partial_tool_input() {
    let partial = calls("{\"query\":");
    for finish in ["length", "max_output_tokens"] {
        let message = anthropic_message("id", "model", "partial", Some(&partial), None, finish);
        assert_eq!(
            message.get("stop_reason").and_then(Json::as_str),
            Some("max_tokens")
        );
        assert_eq!(
            message
                .get("content")
                .and_then(Json::as_array)
                .unwrap()
                .len(),
            1
        );
        let stream = anthropic_stream("id", "model", "partial", Some(&partial), None, finish);
        assert!(stream.contains("max_tokens"));
        assert!(!stream.contains("tool_use"));
    }
    let message = anthropic_message("id", "model", "", Some(&partial), None, "length");
    assert_eq!(message.get("type").and_then(Json::as_str), Some("error"));
}

#[test]
fn completed_tools_retain_arguments_and_length_has_priority() {
    let tools = calls("{\"query\":\"hello\"}");
    let message = anthropic_message("id", "model", "", Some(&tools), None, "tool_calls");
    assert_eq!(
        message.get("stop_reason").and_then(Json::as_str),
        Some("tool_use")
    );
    let block = &message.get("content").and_then(Json::as_array).unwrap()[0];
    assert_eq!(
        block.get("id").and_then(Json::as_str),
        Some("call_verified")
    );
    assert_eq!(
        block
            .get("input")
            .unwrap()
            .get("query")
            .and_then(Json::as_str),
        Some("hello")
    );
    let message = anthropic_message("id", "model", "", Some(&tools), None, "length");
    assert_eq!(
        message.get("stop_reason").and_then(Json::as_str),
        Some("max_tokens")
    );
    for invalid in ["{", "null", "[]"] {
        let tools = calls(invalid);
        let stream = anthropic_stream("id", "model", "", Some(&tools), None, "tool_calls");
        assert!(stream.starts_with("event: error\n"));
    }
}

#[test]
fn intake_conversion_preserves_gateway_budget_controls() {
    let body = object([
        ("model", Json::string("test")),
        (
            "messages",
            Json::Array(vec![object([
                ("role", Json::string("user")),
                ("content", Json::string("hello")),
            ])]),
        ),
        ("stream", Json::Bool(true)),
        ("require_metering", Json::Bool(true)),
        ("max_cost_usd", Json::number(0.25)),
    ]);
    let (shape, converted) = to_upstream_openai(ClientShape::Anthropic, Some(body)).unwrap();
    assert!(shape == ClientShape::OpenAiChat);
    let converted = converted.unwrap();
    assert!(metering::required(Some(&converted)));
    assert_eq!(converted.get("max_cost_usd"), Some(&Json::number(0.25)));
    assert_eq!(converted.get("stream"), Some(&Json::Bool(false)));
}
