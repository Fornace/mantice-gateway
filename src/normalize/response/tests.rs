use super::*;

fn prepared(provider_shape: &str, direct: bool) -> PreparedRequest {
    PreparedRequest {
        method: "POST".into(),
        url: "http://localhost".into(),
        headers: vec![],
        body: b"{}".to_vec(),
        direct,
        legacy_completion_chat_adapter: false,
        provider_shape: provider_shape.into(),
        adapter: None,
    }
}

fn upstream_body() -> Vec<u8> {
    br#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-test","content":[{"type":"text","text":"checking"},{"type":"tool_use","id":"call_1","name":"lookup","input":{"q":"x"}}],"stop_reason":"tool_use","usage":{"input_tokens":10,"cache_read_input_tokens":4,"output_tokens":2}}"#.to_vec()
}

/// F1 seam: an Anthropic upstream message converted by the normalizer must
/// yield the same text, tool_calls and finish_reason the OpenAI extraction
/// path produces, and the synthetic stream must carry the tool calls.
#[test]
fn anthropic_message_feeds_extraction_and_synthetic_stream() {
    let parsed = Json::parse(&upstream_body()).unwrap();
    assert!(anthropic_response::is_anthropic_message(&parsed));
    let converted = anthropic_response::to_chat_completion(&parsed, "fallback");
    // The exact extraction steps normalize_response performs after the swap.
    assert_eq!(extract_response_text("openai", &converted), "checking");
    let choice = &converted.get("choices").and_then(Json::as_array).unwrap()[0];
    assert_eq!(
        choice.get("finish_reason").and_then(Json::as_str),
        Some("tool_calls")
    );
    let tool_calls = choice
        .get("message")
        .unwrap()
        .get("tool_calls")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(tool_calls.len(), 1);
    assert_eq!(
        tool_calls[0]
            .get("function")
            .unwrap()
            .get("arguments")
            .and_then(Json::as_str),
        Some("{\"q\":\"x\"}")
    );
    let usage = converted.get("usage").unwrap();
    assert_eq!(usage.get("prompt_tokens").and_then(Json::as_u64), Some(14));
    // Synthetic stream: tool_calls must reach streaming OpenAI clients.
    let response = synthetic_stream(
        ClientShape::OpenAiChat,
        "id",
        "model",
        "checking",
        None,
        choice.get("message").unwrap().get("tool_calls"),
        None,
        Some(usage),
        "tool_calls",
    );
    let body = String::from_utf8_lossy(&response.body);
    assert!(body.contains("\"tool_calls\""));
    assert!(body.contains("lookup"));
    // Synthetic stream for an Anthropic client: the same parts must come back
    // as tool_use blocks in Anthropic SSE (converted client path).
    let response = synthetic_stream(
        ClientShape::Anthropic,
        "id",
        "model",
        "checking",
        None,
        choice.get("message").unwrap().get("tool_calls"),
        Some(usage),
        None,
        "tool_calls",
    );
    let body = String::from_utf8_lossy(&response.body);
    assert!(body.contains("event: content_block_start"));
    assert!(body.contains("\"tool_use\""));
    assert!(body.contains("\"stop_reason\":\"tool_use\""));
}

/// Native passthrough returns the upstream Anthropic message byte-for-byte
/// with status passthrough (F8: no admin inject take on this branch).
#[test]
fn native_anthropic_responses_pass_through_verbatim() {
    let response = native_anthropic_verbatim(CurlResponse {
        status: 200,
        content_type: "application/json".into(),
        retry_after: None,
        wire: None,
        body: upstream_body(),
    });
    assert_eq!(response.status, 200);
    assert_eq!(response.body, upstream_body());
    assert_eq!(response.content_type, "application/json");
}

#[test]
fn native_anthropic_predicate_needs_direct_anthropic_client() {
    let direct = prepared("anthropic", true);
    assert!(native_anthropic(&direct, ClientShape::Anthropic));
    // Translated anthropic upstream for an OpenAI client is not native.
    assert!(!native_anthropic(&direct, ClientShape::OpenAiChat));
    let converted = prepared("anthropic", false);
    assert!(!native_anthropic(&converted, ClientShape::Anthropic));
    assert!(!native_anthropic(
        &prepared("openai", true),
        ClientShape::Anthropic
    ));
}
