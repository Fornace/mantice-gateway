use super::*;

fn convert(body: &str) -> Result<Json, String> {
    anthropic_to_openai_chat(&Json::parse(body.as_bytes()).unwrap())
}

fn with_warnings(body: &Json) -> Result<(Json, Vec<String>), String> {
    let _scope = adapter_warnings::Scope::new();
    let body = anthropic_to_openai_chat(body)?;
    Ok((body, adapter_warnings::all()))
}

#[test]
fn ordered_user_text_and_images_survive_shared_conversion() {
    let converted = convert(r#"{"messages":[{"role":"user","content":[{"type":"text","text":"before"},{"type":"image","source":{"type":"url","url":"https://example.com/image.png"}},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"aGVsbG8="}},{"type":"text","text":"after"}]}]}"#).unwrap();
    let messages = converted.get("messages").unwrap().as_array().unwrap();
    let parts = messages[0].get("content").unwrap().as_array().unwrap();
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0].get("text").and_then(Json::as_str), Some("before"));
    assert_eq!(
        parts[1]
            .get("image_url")
            .unwrap()
            .get("url")
            .and_then(Json::as_str),
        Some("https://example.com/image.png")
    );
    assert_eq!(
        parts[2]
            .get("image_url")
            .unwrap()
            .get("url")
            .and_then(Json::as_str),
        Some("data:image/png;base64,aGVsbG8=")
    );
    assert_eq!(parts[3].get("text").and_then(Json::as_str), Some("after"));
}

#[test]
fn unsupported_content_and_thinking_continue_with_warnings() {
    for kind in [
        "document",
        "thinking",
        "redacted_thinking",
        "future_content",
    ] {
        let raw = format!(r#"{{"messages":[{{"role":"user","content":[{{"type":"{kind}"}}]}}]}}"#);
        let body = Json::parse(raw.as_bytes()).unwrap();
        let (_, warnings) = with_warnings(&body).unwrap();
        assert!(!warnings.is_empty());
        assert!(to_upstream_openai(ClientShape::Anthropic, Some(body)).is_ok());
    }
    for thinking in [
        r#"{"type":"enabled","budget_tokens":1024}"#,
        r#"{"type":"adaptive"}"#,
        r#"{"type":"disabled"}"#,
    ] {
        let body = Json::parse(
            format!(r#"{{"thinking":{thinking},"messages":[{{"role":"user","content":"hi"}}]}}"#)
                .as_bytes(),
        )
        .unwrap();
        let (_, warnings) = with_warnings(&body).unwrap();
        assert!(!warnings.is_empty());
    }
    assert!(convert(r#"{"system":[{"type":"image","source":{"type":"url","url":"https://example.com/x"}}],"messages":[]}"#).is_ok());
}

#[test]
fn full_tool_loop_keeps_result_blocks_and_message_order() {
    let converted = convert(r#"{"messages":[{"role":"assistant","content":[{"type":"text","text":"checking"},{"type":"tool_use","id":"call_1","name":"lookup","input":{"q":1}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":[{"type":"text","text":"first"},{"type":"text","text":"second"}]},{"type":"text","text":"continue"}]}]}"#).unwrap();
    let messages = converted.get("messages").unwrap().as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(
        messages[0].get("role").and_then(Json::as_str),
        Some("assistant")
    );
    assert_eq!(messages[1].get("role").and_then(Json::as_str), Some("tool"));
    assert_eq!(
        messages[1].get("tool_call_id").and_then(Json::as_str),
        Some("call_1")
    );
    let parts = messages[1].get("content").unwrap().as_array().unwrap();
    assert_eq!(parts[0].get("text").and_then(Json::as_str), Some("first"));
    assert_eq!(parts[1].get("text").and_then(Json::as_str), Some("second"));
    assert_eq!(messages[2].get("role").and_then(Json::as_str), Some("user"));
}

#[test]
fn result_errors_keep_evidence_and_unsupported_forms_warn() {
    let converted = convert(r#"{"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","is_error":true,"content":"failed"}]}]}"#).unwrap();
    let result = converted.get("messages").unwrap().as_array().unwrap()[0]
        .get("content")
        .unwrap()
        .as_str()
        .unwrap();
    let result = Json::parse(result.as_bytes()).unwrap();
    assert_eq!(result.get("is_error"), Some(&Json::Bool(true)));
    assert_eq!(result.get("content").and_then(Json::as_str), Some("failed"));
    for raw in [
        r#"{"messages":[{"role":"user","content":[{"type":"text","text":"before"},{"type":"tool_result","tool_use_id":"call_1","content":"result"}]}]}"#,
        r#"{"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":[{"type":"image","source":{"type":"url","url":"https://example.com/x"}}]}]}]}"#,
        r#"{"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"call_1","name":"lookup","input":{}},{"type":"text","text":"after"}]}]}"#,
    ] {
        let body = Json::parse(raw.as_bytes()).unwrap();
        let (_, warnings) = with_warnings(&body).unwrap();
        assert!(!warnings.is_empty(), "missing warning: {raw}");
    }
}

#[test]
fn stop_sequences_map_exactly_and_invalid_controls_reject() {
    let body = convert(r#"{"messages":[{"role":"user","content":"hello"}],"stop_sequences":["STOP","END"],"require_metering":true,"max_cost_usd":0.5}"#).unwrap();
    assert_eq!(
        body.get("stop"),
        Some(&Json::Array(vec![
            Json::string("STOP"),
            Json::string("END")
        ]))
    );
    assert!(metering::required(Some(&body)));
    assert_eq!(body.get("max_cost_usd"), Some(&Json::number(0.5)));
    for stop in [r#""STOP""#, "[1]", "[null]", r#"[""]"#] {
        assert!(convert(&format!(r#"{{"messages":[],"stop_sequences":{stop}}}"#)).is_err());
    }
    assert!(
        convert(r#"{"messages":[],"tools":[{"type":"web_search_20250305","name":"web_search"}]}"#)
            .is_ok()
    );
    assert!(convert(r#"{"messages":[],"tool_choice":{"type":"unknown"}}"#).is_ok());
}

#[test]
fn signed_thinking_and_plain_documents_preserve_readable_text() {
    let body = Json::parse(br#"{"thinking":{"type":"disabled"},"messages":[{"role":"assistant","content":[{"type":"thinking","thinking":"considered answer","signature":"opaque"},{"type":"text","text":"answer"}]},{"role":"user","content":[{"type":"document","source":{"type":"text","data":"readable document"}}]}]}"#).unwrap();
    let (converted, warnings) = with_warnings(&body).unwrap();
    let wire = converted.encode();
    assert!(wire.contains("considered answer"));
    assert!(wire.contains("readable document"));
    assert!(!wire.contains("opaque"));
    assert!(warnings.len() >= 3);
}

#[test]
fn malformed_tool_structure_still_returns_client_error() {
    for raw in [
        r#"{"messages":[{"role":"assistant","content":[{"type":"tool_use","name":"lookup","input":{}}]}]}"#,
        r#"{"messages":[{"role":"assistant","content":[{"type":"tool_use","id":"call_1","name":"lookup","input":"bad"}]}]}"#,
    ] {
        assert!(convert(raw).is_err());
    }
}
