use super::*;

fn usable(shape: ClientShape, provider_shape: &str, direct: bool, body: &str) -> bool {
    let prepared = PreparedRequest {
        method: "POST".into(),
        url: "http://localhost".into(),
        headers: vec![],
        body: b"{}".to_vec(),
        direct,
        legacy_completion_chat_adapter: false,
        provider_shape: provider_shape.into(),
        adapter: None,
    };
    let response = CurlResponse {
        status: 200,
        content_type: "application/json".into(),
        retry_after: None,
        wire: None,
        body: body.as_bytes().to_vec(),
    };
    response_has_usable_content(shape, &prepared, &response)
}

#[test]
fn buffered_chat_distinguishes_empty_and_measured_length() {
    for direct in [false, true] {
        for tokens in [0, 20] {
            let body = format!(
                "{{\"choices\":[{{\"message\":{{\"content\":\"\"}},\"finish_reason\":\"length\"}}],\"usage\":{{\"completion_tokens\":{tokens}}}}}"
            );
            assert_eq!(
                usable(ClientShape::OpenAiChat, "openai-chat", direct, &body),
                tokens > 0
            );
            if !direct {
                // Native Gemini measures thinking separately from visible tokens.
                // A full reasoning budget is a length terminal, not an empty retry.
                let native = format!(
                    "{{\"candidates\":[{{\"content\":{{\"parts\":[]}},\"finishReason\":\"MAX_TOKENS\"}}],\"usageMetadata\":{{\"candidatesTokenCount\":0,\"thoughtsTokenCount\":{tokens}}}}}"
                );
                assert_eq!(
                    usable(ClientShape::OpenAiChat, "gemini", false, &native),
                    tokens > 0
                );
            }
        }
    }
}

#[test]
fn native_anthropic_tool_use_is_usable() {
    assert!(usable(
        ClientShape::Anthropic,
        "anthropic",
        true,
        r#"{"type":"message","content":[{"type":"tool_use","id":"call_1","name":"lookup","input":{}}],"stop_reason":"tool_use"}"#,
    ));
}

#[test]
fn native_responses_distinguishes_empty_and_measured_incomplete() {
    for tokens in [0, 20] {
        let body = format!(
            "{{\"object\":\"response\",\"status\":\"incomplete\",\"output\":[],\"incomplete_details\":{{\"reason\":\"max_output_tokens\"}},\"usage\":{{\"output_tokens\":{tokens}}}}}"
        );
        assert_eq!(
            usable(
                ClientShape::OpenAiResponses,
                "openai-responses",
                true,
                &body
            ),
            tokens > 0
        );
    }
}
