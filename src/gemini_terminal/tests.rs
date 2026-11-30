use super::*;
fn value(reason: &str) -> Json {
    let mut candidate =
        Json::parse(br#"{"content":{"parts":[{"functionCall":{"name":"lookup","args":{}}}]}}"#)
            .unwrap();
    if let Json::Object(fields) = &mut candidate {
        fields.insert("finishReason".into(), Json::string(reason));
    }
    object([("candidates", Json::Array(vec![candidate]))])
}
fn response(body: Json) -> CurlResponse {
    CurlResponse {
        status: 200,
        content_type: "application/json".into(),
        retry_after: None,
        wire: None,
        body: body.encode().into_bytes(),
    }
}
#[test]
fn limit_and_policy_terminals_override_tool_presence() {
    assert_eq!(classify(Some("STOP"), true).unwrap(), "tool_calls");
    assert_eq!(classify(Some("MAX_TOKENS"), true).unwrap(), "length");
    for reason in [
        "SAFETY",
        "RECITATION",
        "BLOCKLIST",
        "PROHIBITED_CONTENT",
        "SPII",
        "IMAGE_SAFETY",
    ] {
        assert!(classify(Some(reason), true).is_err());
        let normalized = normalize("gemini", response(value(reason)));
        assert_eq!(normalized.status, 400, "gemini {reason}");
        assert!(String::from_utf8_lossy(&normalized.body).contains("content_policy_violation"));
        assert!(!String::from_utf8_lossy(&normalized.body).contains("functionCall"));
    }
}
#[test]
fn unknown_missing_and_invalid_function_terminals_are_errors() {
    for reason in [
        None,
        Some(""),
        Some("OTHER"),
        Some("FINISH_REASON_UNSPECIFIED"),
        Some("MALFORMED_FUNCTION_CALL"),
        Some("UNEXPECTED_TOOL_CALL"),
        Some("FUTURE_REASON"),
    ] {
        assert!(classify(reason, true).is_err());
    }
    assert_eq!(normalize("gemini", response(value("OTHER"))).status, 502);
    assert_eq!(normalize("gemini", response(value("STOP"))).status, 200);
    assert_eq!(
        normalize("gemini", response(value("MAX_TOKENS"))).status,
        200
    );
}
#[test]
fn prompt_block_without_candidate_is_explicit_and_reported_usage_survives() {
    let body = object([
        (
            "promptFeedback",
            object([("blockReason", Json::string("SAFETY"))]),
        ),
        (
            "usageMetadata",
            object([("promptTokenCount", Json::number(42))]),
        ),
    ]);
    let normalized = normalize("gemini", response(body));
    assert_eq!(normalized.status, 400);
    let parsed = Json::parse(&normalized.body).unwrap();
    assert_eq!(
        parsed
            .get("usageMetadata")
            .unwrap()
            .get("promptTokenCount")
            .and_then(Json::as_u64),
        Some(42)
    );
    let existing = object([(
        "error",
        object([
            ("code", Json::number(429)),
            ("message", Json::string("quota")),
        ]),
    )]);
    assert!(
        String::from_utf8_lossy(&normalize("gemini", response(existing)).body).contains("quota")
    );
}

#[test]
fn malformed_buffered_function_calls_do_not_disappear_into_success() {
    for call in [
        r#"{"args":[]}"#,
        r#"{"name":"","args":{}}"#,
        r#"{"name":"lookup","args":[]}"#,
    ] {
        let body = Json::parse(format!(r#"{{"candidates":[{{"finishReason":"STOP","content":{{"parts":[{{"text":"Checking"}},{{"functionCall":{call}}}]}}}}]}}"#).as_bytes()).unwrap();
        let normalized = normalize("gemini", response(body));
        assert_eq!(normalized.status, 502);
        assert!(String::from_utf8_lossy(&normalized.body).contains("upstream_invalid_tool_call"));
    }
}
#[test]
fn unfamiliar_terminal_retains_usable_text_with_warning_on_same_adapter() {
    let _scope = adapter_warnings::Scope::new();
    let body=Json::parse(br#"{"candidates":[{"finishReason":"OTHER","content":{"parts":[{"text":"usable answer"}]}}]}"#).unwrap();
    assert_eq!(classify_response(&body, false, false).unwrap(), "stop");
    assert_eq!(normalize("gemini", response(body)).status, 200);
    assert!(
        adapter_warnings::all()
            .iter()
            .any(|w| w.contains("usable output"))
    );
}

#[test]
fn malformed_omitted_candidate_does_not_reject_first_answer() {
    let _scope = adapter_warnings::Scope::new();
    let value = Json::parse(br#"{"candidates":[{"finishReason":"STOP","content":{"parts":[{"text":"usable answer"}]}},{"content":{"parts":[{"functionCall":{"args":[]}}]}}]}"#).unwrap();
    assert!(rejection(&value).is_none());
    assert!(!adapter_warnings::all().is_empty());
}
