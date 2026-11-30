use super::*;

fn incomplete(usage: &str) -> Vec<u8> {
    format!(
        "data: {{\"type\":\"response.incomplete\",\"response\":{{\"status\":\"incomplete\",\"output\":[],\"incomplete_details\":{{\"reason\":\"max_output_tokens\"}},\"usage\":{usage}}}}}\n\n"
    )
    .into_bytes()
}

#[test]
fn empty_unmeasured_length_stays_uncommitted() {
    for usage in ["null", "{\"input_tokens\":10,\"output_tokens\":0}"] {
        let mut translator = ResponsesChatStream::new("test");
        assert!(translator.push(&incomplete(usage)).is_empty());
        assert!(translator.finish().is_empty());
        assert!(translator.failure().is_none());
    }
}

#[test]
fn hidden_reasoning_exhaustion_preserves_length_and_usage() {
    let mut translator = ResponsesChatStream::new("test");
    let output = translator.push(&incomplete(
        "{\"input_tokens\":10,\"output_tokens\":20,\"output_tokens_details\":{\"reasoning_tokens\":20}}",
    ));
    let output = String::from_utf8(output).unwrap();
    assert!(output.contains("\"finish_reason\":\"length\""));
    assert!(output.contains("\"completion_tokens\":20"));
    assert!(output.contains("data: [DONE]"));
    assert!(translator.finish().is_empty());
    assert!(translator.failure().is_none());
}

#[test]
fn partial_text_and_reasoning_are_not_replayed() {
    for kind in [
        "response.output_text.delta",
        "response.reasoning_summary_text.delta",
    ] {
        let mut translator = ResponsesChatStream::new("test");
        let delta = format!("data: {{\"type\":\"{kind}\",\"delta\":\"partial\"}}\n\n");
        assert!(!translator.push(delta.as_bytes()).is_empty());
        let output = String::from_utf8(translator.push(&incomplete("null"))).unwrap();
        assert!(output.contains("\"finish_reason\":\"length\""));
    }
}

#[test]
fn partial_tool_call_keeps_length_terminal() {
    let mut translator = ResponsesChatStream::new("test");
    let added = br#"data: {"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","call_id":"call_1","name":"lookup"}}

"#;
    let output = String::from_utf8(translator.push(added)).unwrap();
    assert!(output.contains("\"tool_calls\""));
    assert!(output.contains("call_1"));
    let terminal = String::from_utf8(translator.push(&incomplete("null"))).unwrap();
    assert!(terminal.contains("\"finish_reason\":\"length\""));
    assert!(translator.finish().is_empty());
}
