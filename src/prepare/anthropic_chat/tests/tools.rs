//! Tool declarations, tool_choice, and the tool_call/tool_result pairing
//! rules of the OpenAI chat to Anthropic messages translation.
use super::*;

#[test]
fn translates_tools_and_named_tool_choice() {
    let body = object([
        (
            "tools",
            Json::Array(vec![object([
                ("type", Json::string("function")),
                (
                    "function",
                    object([
                        ("name", Json::string("lookup")),
                        ("description", Json::string("find things")),
                        ("parameters", object([("type", Json::string("object"))])),
                    ]),
                ),
            ])]),
        ),
        (
            "tool_choice",
            object([
                ("type", Json::string("function")),
                ("function", object([("name", Json::string("lookup"))])),
            ]),
        ),
        (
            "messages",
            Json::Array(vec![openai_message("user", Json::string("hi"))]),
        ),
    ]);
    let wire = request(body).unwrap();
    let tool = &wire.get("tools").and_then(Json::as_array).unwrap()[0];
    assert_eq!(tool.get("name").and_then(Json::as_str), Some("lookup"));
    assert_eq!(
        tool.get("description").and_then(Json::as_str),
        Some("find things")
    );
    assert!(tool.get("input_schema").is_some());
    assert_eq!(
        wire.get("tool_choice")
            .unwrap()
            .get("type")
            .and_then(Json::as_str),
        Some("tool")
    );
}

#[test]
fn string_tool_choice_translates_to_anthropic_objects() {
    for (openai, anthropic) in [("auto", "auto"), ("none", "none"), ("required", "any")] {
        let body = object([
            ("tool_choice", Json::string(openai)),
            (
                "messages",
                Json::Array(vec![openai_message("user", Json::string("hi"))]),
            ),
        ]);
        let wire = request(body).unwrap();
        assert_eq!(
            wire.get("tool_choice")
                .unwrap()
                .get("type")
                .and_then(Json::as_str),
            Some(anthropic),
            "tool_choice {openai} must become an Anthropic object"
        );
        assert!(matches!(wire.get("tool_choice"), Some(Json::Object(_))));
    }
}

#[test]
fn unknown_string_tool_choice_is_rejected() {
    let body = object([
        ("tool_choice", Json::string("sometimes")),
        (
            "messages",
            Json::Array(vec![openai_message("user", Json::string("hi"))]),
        ),
    ]);
    assert!(request(body).is_err());
}

#[test]
fn non_function_tools_are_rejected() {
    let body = object([
        (
            "tools",
            Json::Array(vec![object([("type", Json::string("web_search"))])]),
        ),
        (
            "messages",
            Json::Array(vec![openai_message("user", Json::string("hi"))]),
        ),
    ]);
    assert!(request(body).is_err());
}

#[test]
fn assistant_tool_calls_become_paired_tool_result_turn() {
    let body = object([(
        "messages",
        Json::Array(vec![
            openai_message("user", Json::string("check")),
            object([
                ("role", Json::string("assistant")),
                ("content", Json::Null),
                (
                    "tool_calls",
                    Json::Array(vec![
                        tool_call("call_1", "lookup", "{\"q\":1}"),
                        tool_call("call_2", "probe", "{}"),
                    ]),
                ),
            ]),
            object([
                ("role", Json::string("tool")),
                ("tool_call_id", Json::string("call_2")),
                ("content", Json::string("second result")),
            ]),
            object([
                ("role", Json::string("tool")),
                ("tool_call_id", Json::string("call_1")),
                ("content", Json::string("first result")),
            ]),
            openai_message("user", Json::string("now what")),
        ]),
    )]);
    let wire = request(body).unwrap();
    let messages = wire.get("messages").and_then(Json::as_array).unwrap();
    assert_eq!(messages.len(), 3);
    let assistant = &messages[1];
    assert_eq!(
        assistant.get("role").and_then(Json::as_str),
        Some("assistant")
    );
    let blocks = assistant.get("content").and_then(Json::as_array).unwrap();
    assert_eq!(
        blocks[0].get("type").and_then(Json::as_str),
        Some("tool_use")
    );
    assert_eq!(
        blocks[0]
            .get("input")
            .unwrap()
            .get("q")
            .and_then(Json::as_u64),
        Some(1)
    );
    // Both results share ONE user turn with the follow-up text merged in.
    let user = &messages[2];
    assert_eq!(user.get("role").and_then(Json::as_str), Some("user"));
    let user_blocks = user.get("content").and_then(Json::as_array).unwrap();
    assert_eq!(user_blocks.len(), 3);
    assert_eq!(
        user_blocks[0].get("type").and_then(Json::as_str),
        Some("tool_result")
    );
    assert_eq!(
        user_blocks[0].get("tool_use_id").and_then(Json::as_str),
        Some("call_2")
    );
    assert_eq!(
        user_blocks[2].get("text").and_then(Json::as_str),
        Some("now what")
    );
}

#[test]
fn invalid_tool_arguments_are_rejected() {
    let body = object([(
        "messages",
        Json::Array(vec![
            object([
                ("role", Json::string("assistant")),
                ("content", Json::Null),
                (
                    "tool_calls",
                    Json::Array(vec![tool_call("call_1", "lookup", "{not json")]),
                ),
            ]),
            object([
                ("role", Json::string("tool")),
                ("tool_call_id", Json::string("call_1")),
                ("content", Json::string("x")),
            ]),
        ]),
    )]);
    assert!(request(body).is_err());
}

#[test]
fn tool_use_without_result_is_rejected() {
    let body = object([(
        "messages",
        Json::Array(vec![
            object([
                ("role", Json::string("assistant")),
                ("content", Json::Null),
                (
                    "tool_calls",
                    Json::Array(vec![tool_call("call_1", "lookup", "{}")]),
                ),
            ]),
            openai_message("user", Json::string("skipped the tool")),
        ]),
    )]);
    assert!(request(body).is_err());
}

#[test]
fn orphan_tool_result_is_rejected() {
    let body = object([(
        "messages",
        Json::Array(vec![
            openai_message("user", Json::string("hi")),
            object([
                ("role", Json::string("tool")),
                ("tool_call_id", Json::string("call_9")),
                ("content", Json::string("orphan")),
            ]),
        ]),
    )]);
    assert!(request(body).is_err());
}
