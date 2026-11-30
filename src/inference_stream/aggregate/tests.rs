use super::*;

fn aggregate(events: &[&str], n: u64) -> CurlResponse {
    let prepared = PreparedRequest {
        method: "POST".into(),
        url: "http://localhost".into(),
        headers: vec![],
        body: format!("{{\"n\":{n}}}").into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "openai-chat".into(),
        adapter: None,
    };
    let mut body = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>();
    body.push_str("data: [DONE]\n\n");
    buffer_sse(
        &prepared,
        ClientShape::OpenAiChat,
        "test",
        CurlResponse {
            status: 200,
            content_type: "text/event-stream".into(),
            retry_after: None,
            wire: None,
            body: body.into_bytes(),
        },
    )
    .unwrap()
}
fn parse(response: &CurlResponse) -> Json {
    Json::parse(&response.body).unwrap()
}

#[test]
fn chat_aggregation_preserves_refusal_and_reasoning() {
    let response = aggregate(
        &[
            r#"{"choices":[{"index":0,"delta":{"reasoning_content":"Think ","reasoning_details":[{"type":"reasoning.text","text":"trace"}]},"finish_reason":null}]}"#,
            r#"{"choices":[{"index":0,"delta":{"reasoning_content":"more","refusal":"No thanks"},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":3}}"#,
        ],
        1,
    );
    assert_eq!(response.status, 200);
    let value = parse(&response);
    let message = value.get("choices").and_then(Json::as_array).unwrap()[0]
        .get("message")
        .unwrap();
    assert_eq!(
        message.get("refusal").and_then(Json::as_str),
        Some("No thanks")
    );
    assert_eq!(
        message.get("reasoning_content").and_then(Json::as_str),
        Some("Think more")
    );
    assert_eq!(
        message
            .get("reasoning_details")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        value
            .get("usage")
            .unwrap()
            .get("completion_tokens")
            .and_then(Json::as_u64),
        Some(3)
    );
}

#[test]
fn chat_aggregation_preserves_multiple_choices_and_terminals() {
    let response = aggregate(
        &[
            r#"{"choices":[{"index":1,"delta":{"content":"Second"},"finish_reason":"length"},{"index":0,"delta":{"content":"First"},"finish_reason":null}]}"#,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
        ],
        2,
    );
    assert_eq!(response.status, 200);
    let value = parse(&response);
    let choices = value.get("choices").and_then(Json::as_array).unwrap();
    assert_eq!(choices.len(), 2);
    for (index, text, finish) in [(0, "First", "stop"), (1, "Second", "length")] {
        assert_eq!(
            choices[index].get("index").and_then(Json::as_u64),
            Some(index as u64)
        );
        assert_eq!(
            choices[index]
                .get("message")
                .unwrap()
                .get("content")
                .and_then(Json::as_str),
            Some(text)
        );
        assert_eq!(
            choices[index].get("finish_reason").and_then(Json::as_str),
            Some(finish)
        );
    }
}

#[test]
fn chat_aggregation_rejects_malformed_content_and_missing_terminals() {
    for event in [
        r#"{"choices":[{"index":0,"delta":{"content":42},"finish_reason":"stop"}]}"#,
        r#"{"choices":[{"index":0,"delta":{"content":"unfinished"},"finish_reason":null}]}"#,
    ] {
        assert_eq!(aggregate(&[event], 1).status, 502, "{event}");
    }
}

#[test]
fn chat_aggregation_keeps_tools_separate_per_choice() {
    let response = aggregate(
        &[
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_a","type":"function","function":{"name":"lookup","arguments":"{"}}]},"finish_reason":null},{"index":1,"delta":{"tool_calls":[{"index":0,"id":"call_b","type":"function","function":{"name":"other","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}}]},"finish_reason":"tool_calls"}]}"#,
        ],
        2,
    );
    assert_eq!(response.status, 200);
    let value = parse(&response);
    let choices = value.get("choices").and_then(Json::as_array).unwrap();
    for (index, id, name) in [(0, "call_a", "lookup"), (1, "call_b", "other")] {
        let calls = choices[index]
            .get("message")
            .unwrap()
            .get("tool_calls")
            .and_then(Json::as_array)
            .unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].get("id").and_then(Json::as_str), Some(id));
        assert_eq!(
            calls[0]
                .get("function")
                .unwrap()
                .get("name")
                .and_then(Json::as_str),
            Some(name)
        );
        assert_eq!(
            calls[0]
                .get("function")
                .unwrap()
                .get("arguments")
                .and_then(Json::as_str),
            Some("{}")
        );
    }
}

#[test]
fn chat_aggregation_rejects_conflicting_or_missing_choices() {
    for events in [
        vec![
            r#"{"choices":[{"index":0,"delta":{"content":"a"},"finish_reason":"stop"}]}"#,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#,
        ],
        vec![
            r#"{"choices":[{"index":0,"delta":{"content":"a"},"finish_reason":"stop"}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"b"},"finish_reason":null}]}"#,
        ],
        vec![
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"a","type":"function","function":{"name":"f","arguments":"{"}}]},"finish_reason":null}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"b","function":{"arguments":"}"}}]},"finish_reason":"tool_calls"}]}"#,
        ],
    ] {
        let response = aggregate(&events, 1);
        assert_eq!(response.status, 502);
        assert!(parse(&response).get("error").is_some());
    }
    assert_eq!(
        aggregate(
            &[r#"{"choices":[{"index":0,"delta":{"content":"only"},"finish_reason":"stop"}]}"#],
            2
        )
        .status,
        200
    );
    assert_eq!(aggregate(&[], 1).status, 502);
}

#[test]
fn partial_tool_arguments_remain_actionable_only_for_length() {
    let partial = r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"a","type":"function","function":{"name":"lookup","arguments":"{"}}]},"finish_reason":"length"}]}"#;
    assert_eq!(aggregate(&[partial], 1).status, 200);
    let invalid = partial.replace("length", "tool_calls");
    assert_eq!(aggregate(&[&invalid], 1).status, 502);
}

#[test]
fn chat_aggregation_retains_reported_spend_on_semantic_failure() {
    let response = aggregate(
        &[
            r#"{"choices":[{"index":0,"delta":{"content":42},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":8,"completion_tokens":3}}"#,
        ],
        1,
    );
    assert_eq!(response.status, 502);
    assert_eq!(
        parse(&response)
            .get("usage")
            .unwrap()
            .get("completion_tokens")
            .and_then(Json::as_u64),
        Some(3)
    );
}

#[test]
fn chat_aggregation_preserves_logprobs_tokens() {
    let response = aggregate(
        &[
            r#"{"choices":[{"index":0,"delta":{"content":"Hi"},"logprobs":{"content":[{"token":"Hi","logprob":-0.1}]},"finish_reason":null}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"!"},"logprobs":{"content":[{"token":"!","logprob":-0.2}]},"finish_reason":"stop"}]}"#,
        ],
        1,
    );
    assert_eq!(response.status, 200);
    let value = parse(&response);
    let choice = &value.get("choices").and_then(Json::as_array).unwrap()[0];
    let tokens = choice
        .get("logprobs")
        .unwrap()
        .get("content")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(tokens.len(), 2);
    assert_eq!(tokens[1].get("token").and_then(Json::as_str), Some("!"));
}

#[test]
fn provider_extensions_and_unsupported_n_are_best_effort_with_notice() {
    let _scope = adapter_warnings::Scope::new();
    let response = aggregate(
        &[
            r#"{"choices":[{"index":0,"delta":{"content":"answer","provider_state":{"version":1}},"finish_reason":null}]}"#,
            r#"{"choices":[{"index":0,"delta":{"provider_state":{"version":2}},"finish_reason":"stop"}]}"#,
        ],
        2,
    );
    assert_eq!(response.status, 200);
    let value = parse(&response);
    let message = value.get("choices").and_then(Json::as_array).unwrap()[0]
        .get("message")
        .unwrap();
    assert_eq!(
        message.get("content").and_then(Json::as_str),
        Some("answer")
    );
    assert_eq!(
        message
            .get("provider_state")
            .unwrap()
            .get("version")
            .and_then(Json::as_u64),
        Some(2)
    );
    assert_eq!(adapter_warnings::all().len(), 2);
}

#[test]
fn custom_tool_extensions_are_preserved_without_fabricating_function_calls() {
    let response = aggregate(
        &[
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"custom_1","type":"custom","custom":{"name":"grammar","input":"first "}}]},"finish_reason":null}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"custom":{"input":"second"}}]},"finish_reason":"tool_calls"}]}"#,
        ],
        1,
    );
    assert_eq!(response.status, 200);
    let value = parse(&response);
    let calls = value.get("choices").and_then(Json::as_array).unwrap()[0]
        .get("message")
        .unwrap()
        .get("tool_calls")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(calls[0].get("type").and_then(Json::as_str), Some("custom"));
    assert_eq!(
        calls[0]
            .get("custom")
            .unwrap()
            .get("input")
            .and_then(Json::as_str),
        Some("first second")
    );
    assert!(calls[0].get("function").is_none());
}
