use super::*;

fn usage() -> Json {
    object([
        ("prompt_tokens", Json::number(23)),
        ("completion_tokens", Json::number(11)),
        ("total_tokens", Json::number(34)),
    ])
}
fn tools() -> Json {
    Json::Array(vec![object([
        ("id", Json::string("call_7")),
        ("type", Json::string("function")),
        (
            "function",
            object([
                ("name", Json::string("lookup")),
                ("arguments", Json::string("{\"q\":7}")),
            ]),
        ),
    ])])
}
fn events(response: &HttpResponse) -> Vec<Json> {
    sse::Frames::new()
        .push(&response.body)
        .iter()
        .filter_map(|frame| sse::payload(&String::from_utf8_lossy(frame)))
        .filter(|data| data != "[DONE]")
        .map(|data| Json::parse(data.as_bytes()).unwrap())
        .collect()
}

#[test]
fn chat_synthetic_retains_text_with_tools_and_actual_usage() {
    let usage = usage();
    let tools = tools();
    for calls in [None, Some(&tools)] {
        let response = synthetic_stream(
            ClientShape::OpenAiChat,
            "id",
            "model",
            "checking",
            None,
            calls,
            None,
            Some(&usage),
            if calls.is_some() {
                "tool_calls"
            } else {
                "stop"
            },
        );
        let events = events(&response);
        let delta = events[0].get("choices").unwrap().as_array().unwrap()[0]
            .get("delta")
            .unwrap();
        assert_eq!(
            delta.get("content").and_then(Json::as_str),
            Some("checking")
        );
        if calls.is_some() {
            assert_eq!(
                delta.get("tool_calls").unwrap().as_array().unwrap()[0]
                    .get("id")
                    .and_then(Json::as_str),
                Some("call_7")
            );
        }
        let tail = events.last().unwrap();
        assert_eq!(tail.get("usage"), Some(&usage));
        assert!(tail.get("choices").unwrap().as_array().unwrap().is_empty());
        assert!(String::from_utf8_lossy(&response.body).ends_with("data: [DONE]\n\n"));
    }
}

#[test]
fn anthropic_synthetic_reports_actual_tokens_and_text_with_tools() {
    let response = synthetic_stream(
        ClientShape::Anthropic,
        "id",
        "model",
        "checking",
        None,
        Some(&tools()),
        None,
        Some(&usage()),
        "tool_calls",
    );
    let events = events(&response);
    let start = events
        .iter()
        .find(|event| event.get("type").and_then(Json::as_str) == Some("message_start"))
        .unwrap();
    let usage = start.get("message").unwrap().get("usage").unwrap();
    assert_eq!(usage.get("input_tokens"), Some(&Json::number(23)));
    assert_eq!(usage.get("output_tokens"), Some(&Json::number(11)));
    let body = String::from_utf8_lossy(&response.body);
    assert!(body.contains("checking"));
    assert!(body.contains("call_7"));
    assert!(body.contains("tool_use"));
}

#[test]
fn generic_responses_preserves_tools_usage_and_terminal_semantics() {
    for (finish, status, terminal) in [
        ("tool_calls", "completed", "response.completed"),
        ("length", "incomplete", "response.incomplete"),
        ("content_filter", "incomplete", "response.incomplete"),
        ("error", "failed", "response.failed"),
    ] {
        let body = responses_from_parts(
            "id",
            "model",
            "partial",
            None,
            Some(&tools()),
            None,
            Some(&usage()),
            finish,
        );
        assert_eq!(body.get("status").and_then(Json::as_str), Some(status));
        let tool = &body.get("output").unwrap().as_array().unwrap()[1];
        assert_eq!(
            tool.get("type").and_then(Json::as_str),
            Some("function_call")
        );
        assert_eq!(tool.get("call_id").and_then(Json::as_str), Some("call_7"));
        assert_eq!(
            tool.get("arguments").and_then(Json::as_str),
            Some("{\"q\":7}")
        );
        assert_eq!(
            body.get("usage").unwrap().get("output_tokens"),
            Some(&Json::number(11))
        );
        let response = synthetic_stream(
            ClientShape::OpenAiResponses,
            "id",
            "model",
            "partial",
            None,
            Some(&tools()),
            None,
            Some(&usage()),
            finish,
        );
        let events = events(&response);
        let last = events.last().unwrap();
        assert_eq!(last.get("type").and_then(Json::as_str), Some(terminal));
        assert_eq!(last.get("response"), Some(&body));
    }
}

#[test]
fn intentional_refusal_survives_each_synthetic_client_shape() {
    for shape in [
        ClientShape::OpenAiChat,
        ClientShape::Anthropic,
        ClientShape::OpenAiResponses,
    ] {
        let response = synthetic_stream(
            shape,
            "id",
            "model",
            "",
            Some("declined"),
            None,
            None,
            Some(&usage()),
            "stop",
        );
        let events = events(&response);
        match shape {
            ClientShape::OpenAiChat => {
                let delta = events[0].get("choices").unwrap().as_array().unwrap()[0]
                    .get("delta")
                    .unwrap();
                assert_eq!(
                    delta.get("refusal").and_then(Json::as_str),
                    Some("declined")
                );
            }
            ClientShape::OpenAiResponses => {
                let complete = events.last().unwrap().get("response").unwrap();
                let part = &complete.get("output").unwrap().as_array().unwrap()[0]
                    .get("content")
                    .unwrap()
                    .as_array()
                    .unwrap()[0];
                assert_eq!(part.get("type").and_then(Json::as_str), Some("refusal"));
                assert_eq!(part.get("refusal").and_then(Json::as_str), Some("declined"));
                assert_eq!(
                    complete.get("status").and_then(Json::as_str),
                    Some("completed")
                );
            }
            ClientShape::Anthropic => {
                let refusal = events.iter().find_map(|event| {
                    event
                        .get("delta")
                        .and_then(|delta| delta.get("text"))
                        .and_then(Json::as_str)
                });
                assert_eq!(refusal, Some("declined"));
                assert!(String::from_utf8_lossy(&response.body).contains("end_turn"));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn anthropic_mixed_text_and_refusal_keep_both_without_duplication() {
    assert_eq!(
        anthropic_text_with_refusal("explanation", Some("declined")),
        "explanation\n\ndeclined"
    );
    let response = synthetic_stream(
        ClientShape::Anthropic,
        "id",
        "model",
        "explanation",
        Some("declined"),
        None,
        None,
        Some(&usage()),
        "stop",
    );
    let body = String::from_utf8(response.body).unwrap();
    assert!(body.contains("explanation\\n\\ndeclined"));
    assert_eq!(body.matches("declined").count(), 1);
}
