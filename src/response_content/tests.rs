use super::*;

fn parsed(body: &str) -> Json {
    Json::parse(body.as_bytes()).unwrap()
}

#[test]
fn distinguishes_empty_metadata_from_real_generated_output() {
    for body in [
        r#"{"type":"response.created","response":{"id":"resp_1","output":[]}}"#,
        r#"{"choices":[{"delta":{"role":"assistant"},"finish_reason":"length"}]}"#,
        r#"{"output":[{"type":"reasoning","summary":[]}]}"#,
        r#"{"choices":[{"message":{"content":"  \n"}}]}"#,
    ] {
        assert!(!has_generated_output(&parsed(body)), "{body}");
    }
    for body in [
        r#"{"output_text":"answer"}"#,
        r#"{"choices":[{"message":{"reasoning_content":"thinking"}}]}"#,
        r#"{"content":[{"type":"tool_use","name":"lookup","input":{}}]}"#,
        r#"{"output":[{"type":"web_search_call","status":"in_progress"}]}"#,
        r#"{"content":[{"type":"server_tool_use","name":"web_search","input":{}}]}"#,
        r#"{"output":[{"type":"message","content":[{"type":"refusal","refusal":"No"}]}]}"#,
    ] {
        assert!(has_generated_output(&parsed(body)), "{body}");
    }
}

#[test]
fn measured_length_uses_output_spend_not_input_spend() {
    for body in [
        r#"{"usage":{"input_tokens":100,"output_tokens":0}}"#,
        r#"{"response":{"usage":{"input_tokens":100}}}"#,
    ] {
        assert!(!length_is_measured(&parsed(body)), "{body}");
    }
    for body in [
        r#"{"response":{"usage":{"output_tokens":20,"output_tokens_details":{"reasoning_tokens":20}}}}"#,
        r#"{"usage":{"completion_tokens":20}}"#,
    ] {
        assert!(length_is_measured(&parsed(body)), "{body}");
    }
}

#[test]
fn hosted_tools_require_conservative_replay_handling() {
    for body in [
        r#"{"tools":[{"type":"web_search"}]}"#,
        r#"{"tools":[{"type":"code_interpreter"}]}"#,
        r#"{"web_search_options":{}}"#,
    ] {
        assert!(has_server_tools(body.as_bytes()), "{body}");
    }
    for body in [
        r#"{}"#,
        r#"{"tools":[{"type":"function","function":{"name":"lookup"}}]}"#,
        r#"{"tools":[{"name":"lookup","input_schema":{"type":"object"}}]}"#,
    ] {
        assert!(!has_server_tools(body.as_bytes()), "{body}");
    }
}
