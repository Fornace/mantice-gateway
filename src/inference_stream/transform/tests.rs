use super::*;

fn transform(responses: bool, tools: bool) -> Transform {
    let body = if tools {
        br#"{"tools":[{"type":"web_search"}]}"#.to_vec()
    } else {
        b"{}".to_vec()
    };
    Transform::for_prepared(
        &PreparedRequest {
            url: "https://unused.example".into(),
            method: "POST".into(),
            headers: Vec::new(),
            body,
            direct: true,
            legacy_completion_chat_adapter: false,
            provider_shape: if responses {
                "openai-responses"
            } else {
                "openai"
            }
            .into(),
            adapter: None,
        },
        "test",
        if responses {
            ClientShape::OpenAiResponses
        } else {
            ClientShape::OpenAiChat
        },
    )
}
fn frame(event: &str) -> Vec<u8> {
    format!("data: {event}\n\n").into_bytes()
}

fn push(stream: &mut Transform, bytes: &[u8]) -> Vec<u8> {
    stream.push(bytes).output
}

#[test]
fn native_scaffolding_waits_but_explicit_incomplete_is_preserved() {
    for responses in [false, true] {
        let mut stream = transform(responses, false);
        let start = if responses {
            r#"{"type":"response.created"}"#
        } else {
            r#"{"choices":[{"delta":{"role":"assistant"}}]}"#
        };
        let bytes = frame(start);
        // Exercise adapter framing, not just already parsed Gate input.
        assert!(push(&mut stream, &bytes[..9]).is_empty());
        assert!(push(&mut stream, &bytes[9..]).is_empty());
        let terminal = if responses {
            r#"{"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"},"usage":{"output_tokens":0}}}"#
        } else {
            r#"{"choices":[{"finish_reason":"length"}],"usage":{"completion_tokens":0}}"#
        };
        let output = push(&mut stream, &frame(terminal));
        let done = push(&mut stream, &frame("[DONE]"));
        if responses {
            let output = String::from_utf8(output).unwrap();
            assert!(output.contains(start));
            assert!(output.contains(terminal));
        } else {
            assert!(output.is_empty());
            assert!(done.is_empty());
        }
        assert!(stream.finish().is_empty());
        assert!(stream.failure_reason().is_none());
    }
}

#[test]
fn native_actual_output_and_usage_release_scaffolding() {
    for event in [
        r#"{"choices":[{"delta":{"content":"hello"}}]}"#,
        r#"{"choices":[{"delta":{"refusal":"declined"}}]}"#,
        r#"{"choices":[{"delta":{"tool_calls":[{"id":"call_1","function":{"name":"lookup","arguments":"{"}}]}}]}"#,
        r#"{"usage":{"completion_tokens":17},"choices":[]}"#,
    ] {
        let mut stream = transform(false, false);
        assert!(
            push(
                &mut stream,
                &frame(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#),
            )
            .is_empty()
        );
        let output = String::from_utf8(push(&mut stream, &frame(event))).unwrap();
        assert!(output.contains("assistant"));
        assert!(output.contains(event));
        let failure = push(
            &mut stream,
            &frame(r#"{"error":{"code":"provider_error","message":"failed"}}"#),
        );
        assert!(!failure.is_empty());
        assert!(stream.failure_reason().is_some());
    }
}

#[test]
fn hosted_tool_empty_terminal_is_visible_failure_without_replay() {
    for responses in [false, true] {
        let mut stream = transform(responses, true);
        let start = if responses {
            r#"{"type":"response.created"}"#
        } else {
            r#"{"choices":[{"delta":{"role":"assistant"}}]}"#
        };
        assert!(!push(&mut stream, &frame(start)).is_empty());
        let terminal = if responses {
            r#"{"type":"response.completed","response":{"output":[]}}"#
        } else {
            r#"{"choices":[{"finish_reason":"stop"}]}"#
        };
        let mut bytes = push(&mut stream, &frame(terminal));
        bytes.extend_from_slice(&stream.finish());
        let output = String::from_utf8(bytes).unwrap();
        assert!(output.contains("upstream_empty_response"));
        assert!(!output.contains("\"finish_reason\":\"stop\""));
        assert!(stream.failure_reason().is_some());
    }
}

#[test]
fn native_responses_text_refusal_tools_and_hidden_usage_are_not_replayed() {
    for event in [
        r#"{"type":"response.output_text.delta","delta":"hello"}"#,
        r#"{"type":"response.refusal.delta","delta":"declined"}"#,
        r#"{"type":"response.output_item.added","item":{"type":"function_call","call_id":"call_1","name":"lookup","arguments":""}}"#,
        r#"{"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"},"usage":{"output_tokens":17}}}"#,
    ] {
        let mut stream = transform(true, false);
        assert!(push(&mut stream, &frame(r#"{"type":"response.created"}"#)).is_empty());
        let output = String::from_utf8(push(&mut stream, &frame(event))).unwrap();
        assert!(output.contains("response.created"));
        assert!(output.contains(event));
        let failure = push(
            &mut stream,
            &frame(
                r#"{"type":"response.failed","response":{"error":{"code":"provider_error","message":"failed"}}}"#,
            ),
        );
        if event.contains("response.incomplete") {
            assert!(stream.terminal());
            assert!(failure.is_empty());
            assert!(stream.failure_reason().is_none());
        } else {
            assert!(!failure.is_empty());
            assert!(stream.failure_reason().is_some());
        }
    }
}

#[test]
fn hosted_chat_length_waits_for_delayed_hidden_usage() {
    let mut stream = transform(false, true);
    assert!(
        !push(
            &mut stream,
            &frame(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#),
        )
        .is_empty()
    );
    assert!(
        push(
            &mut stream,
            &frame(r#"{"choices":[{"finish_reason":"length"}]}"#),
        )
        .is_empty()
    );
    let output = String::from_utf8(push(
        &mut stream,
        &frame(r#"{"choices":[],"usage":{"completion_tokens":21}}"#),
    ))
    .unwrap();
    assert!(output.contains("length"));
    assert!(!output.contains("upstream_empty_response"));
    assert!(!push(&mut stream, &frame("[DONE]")).is_empty());
    assert!(stream.finish().is_empty());
    assert!(stream.failure_reason().is_none());
}

#[test]
fn stops_at_the_expected_protocol_terminal_even_in_a_shared_chunk() {
    let mut stream = transform(false, false);
    let early = frame(r#"{"type":"message_stop"}"#);
    stream.push(&early);
    assert!(!stream.terminal());
    let partial = b"data: [DO";
    stream.push(partial);
    assert!(!stream.terminal());
    let result = stream.push(b"NE]\n\ndata: {\"after_terminal\":true}\n\n");
    assert!(stream.terminal());
    assert_eq!(result.boundary, b"data: [DONE]\n\n");
    assert!(stream.push(&early).boundary.is_empty());
}

#[test]
fn suppressed_usage_frames_remain_on_the_boundary() {
    let mut stream = transform(false, true);
    // Hosted-tool gate holds protocol scaffolding until real output exists;
    // a usage-only terminal chunk is part of that suppressed scaffolding.
    let pushed = stream.push(&frame(
        r#"{"choices":[{"finish_reason":"length"}],"usage":{"prompt_tokens":11,"completion_tokens":0}}"#,
    ));
    assert!(pushed.output.is_empty());
    assert!(String::from_utf8_lossy(&pushed.boundary).contains("\"usage\""));
}
