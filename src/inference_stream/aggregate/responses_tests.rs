use super::*;

fn aggregate(events: &[&str]) -> CurlResponse {
    let prepared = PreparedRequest {
        method: "POST".into(),
        url: "http://localhost".into(),
        headers: vec![],
        body: b"{}".to_vec(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "openai-responses".into(),
        adapter: None,
    };
    let mut body = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>();
    body.push_str("data: [DONE]\n\n");
    buffer_sse(
        &prepared,
        ClientShape::OpenAiResponses,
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

#[test]
fn responses_aggregation_requires_consistent_typed_terminal() {
    for events in [
        vec![],
        vec![r#"{"type":"response.output_text.delta","delta":"partial"}"#],
        vec![r#"{"type":"response.completed","response":{}}"#],
        vec![r#"{"type":"response.completed","response":{"status":"incomplete"}}"#],
    ] {
        let response = aggregate(&events);
        assert_eq!(response.status, 502);
        assert!(Json::parse(&response.body).unwrap().get("error").is_some());
    }
}

#[test]
fn responses_aggregation_preserves_incomplete_metadata_and_usage() {
    let response = aggregate(&[
        r#"{"type":"response.output_text.delta","delta":"partial"}"#,
        r#"{"type":"response.incomplete","response":{"id":"resp_1","status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"usage":{"input_tokens":10,"output_tokens":20}}}"#,
    ]);
    assert_eq!(response.status, 200);
    let value = Json::parse(&response.body).unwrap();
    assert_eq!(
        value.get("status").and_then(Json::as_str),
        Some("incomplete")
    );
    assert_eq!(
        value
            .get("incomplete_details")
            .unwrap()
            .get("reason")
            .and_then(Json::as_str),
        Some("max_output_tokens")
    );
    assert_eq!(
        value
            .get("usage")
            .unwrap()
            .get("output_tokens")
            .and_then(Json::as_u64),
        Some(20)
    );
    assert!(value.get("output").unwrap().encode().contains("partial"));
}

#[test]
fn responses_aggregation_preserves_refusal_only_output() {
    let response = aggregate(&[
        r#"{"type":"response.refusal.delta","delta":"No"}"#,
        r#"{"type":"response.refusal.done","refusal":"No thanks"}"#,
        r#"{"type":"response.completed","response":{"status":"completed","usage":{"output_tokens":2}}}"#,
    ]);
    assert_eq!(response.status, 200);
    let value = Json::parse(&response.body).unwrap();
    let output = value.get("output").and_then(Json::as_array).unwrap();
    let content = output[0].get("content").and_then(Json::as_array).unwrap();
    assert_eq!(
        content[0].get("type").and_then(Json::as_str),
        Some("refusal")
    );
    assert_eq!(
        content[0].get("refusal").and_then(Json::as_str),
        Some("No thanks")
    );
}

#[test]
fn responses_terminal_cannot_silently_discard_observed_output() {
    let response = aggregate(&[
        r#"{"type":"response.output_text.delta","delta":"partial"}"#,
        r#"{"type":"response.completed","response":{"status":"completed","output":[]}}"#,
    ]);
    assert_eq!(response.status, 502);
}

#[test]
fn unassembled_structured_output_warns_and_output_cannot_follow_terminal() {
    let _scope = adapter_warnings::Scope::new();
    let reasoning =
        r#"{"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"Think"}"#;
    let terminal = r#"{"type":"response.completed","response":{"status":"completed"}}"#;
    assert_eq!(aggregate(&[reasoning, terminal]).status, 200);
    assert_eq!(adapter_warnings::all().len(), 1);
    let final_item = r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","summary":[{"type":"summary_text","text":"Think"}]}}"#;
    let response = aggregate(&[reasoning, final_item, terminal]);
    assert_eq!(response.status, 200);
    assert!(
        Json::parse(&response.body)
            .unwrap()
            .get("output")
            .unwrap()
            .encode()
            .contains("Think")
    );
    assert_eq!(aggregate(&[terminal, reasoning]).status, 502);
}
