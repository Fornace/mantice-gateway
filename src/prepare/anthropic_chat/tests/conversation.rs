//! Conversation-shape translation: system concatenation, sampling and stop
//! passthrough with cache breakpoints, and the native-client round trip.
use super::*;

#[test]
fn leading_system_hoists_later_system_stays_in_flow() {
    let body = object([(
        "messages",
        Json::Array(vec![
            openai_message("system", Json::string("first")),
            openai_message("user", Json::string("hi")),
            openai_message("system", Json::string("second")),
            openai_message("assistant", Json::string("hello")),
        ]),
    )]);
    let wire = request(body).unwrap();
    // Only the leading contiguous system run reaches the top-level field.
    let system = &wire.get("system").and_then(Json::as_array).unwrap();
    assert_eq!(system.len(), 1);
    assert_eq!(system[0].get("text").and_then(Json::as_str), Some("first"));
    // A later system message stays chronological: a text block at its
    // position in the flow, merged into the surrounding user turn.
    let messages = wire.get("messages").and_then(Json::as_array).unwrap();
    assert_eq!(messages.len(), 2);
    let blocks = messages[0].get("content").and_then(Json::as_array).unwrap();
    assert_eq!(
        blocks
            .iter()
            .map(|block| block.get("text").and_then(Json::as_str))
            .collect::<Vec<_>>(),
        vec![Some("hi"), Some("second")]
    );
    assert_eq!(
        messages[1].get("role").and_then(Json::as_str),
        Some("assistant")
    );
}

#[test]
fn late_system_keeps_shared_history_bytes_stable() {
    // Turn 2 replays turn 1 verbatim, then appends a late system message and
    // the next user turn. Hoisting LATE into system (the old behavior)
    // rewrote the top-level prefix every turn and destroyed prompt-cache
    // stability plus chronology; the leading history must stay byte-stable.
    let turn = || {
        vec![
            object([
                ("role", Json::string("system")),
                ("content", Json::string("SYS")),
            ]),
            openai_message("user", Json::string("run")),
            object([
                ("role", Json::string("assistant")),
                ("content", Json::Null),
                (
                    "tool_calls",
                    Json::Array(vec![tool_call("call_1", "report", "{\"v\":\"x\"}")]),
                ),
            ]),
            object([
                ("role", Json::string("tool")),
                ("tool_call_id", Json::string("call_1")),
                ("content", Json::string("ok")),
            ]),
        ]
    };
    let mut turn2 = turn();
    turn2.push(object([
        ("role", Json::string("system")),
        ("content", Json::string("LATE")),
    ]));
    turn2.push(openai_message("user", Json::string("NEXT")));
    let wire1 = request(object([("messages", Json::Array(turn()))])).unwrap();
    let wire2 = request(object([("messages", Json::Array(turn2))])).unwrap();
    // Top-level system holds only the leading run: byte-identical across turns.
    assert_eq!(
        wire1.get("system").unwrap().encode(),
        wire2.get("system").unwrap().encode()
    );
    assert!(!wire2.get("system").unwrap().encode().contains("LATE"));
    fn messages(wire: &Json) -> Vec<Json> {
        wire.get("messages")
            .and_then(Json::as_array)
            .unwrap()
            .to_vec()
    }
    let m1 = messages(&wire1);
    let m2 = messages(&wire2);
    assert_eq!(m1.len(), 3);
    // The shared history keeps identical leading bytes: the first two
    // messages encode raw-byte identical in both turns, and the final
    // turn's tool_result block (with its write breakpoint) is untouched.
    for index in 0..2 {
        assert_eq!(m1[index].encode(), m2[index].encode());
    }
    fn blocks(message: &Json) -> Vec<Json> {
        message
            .get("content")
            .and_then(Json::as_array)
            .unwrap()
            .to_vec()
    }
    let b1 = blocks(&m1[2]);
    let b2 = blocks(&m2[2]);
    assert_eq!(b1[0].encode(), b2[0].encode());
    assert!(
        b1[0].get("cache_control").is_some(),
        "breakpoint stays on the tool_result block"
    );
    // LATE is placed after the shared history, chronologically in the flow.
    assert_eq!(b2[1].get("text").and_then(Json::as_str), Some("LATE"));
    assert_eq!(b2[2].get("text").and_then(Json::as_str), Some("NEXT"));
}

#[test]
fn sampling_and_stop_passthrough_with_breakpoints() {
    let body = object([
        ("temperature", Json::number(0)),
        ("top_p", Json::number(9)),
        ("stop", Json::Array(vec![Json::string("END")])),
        (
            "messages",
            Json::Array(vec![
                openai_message("user", Json::string("one")),
                openai_message("assistant", Json::string("two")),
                openai_message("user", Json::string("three")),
                openai_message("assistant", Json::string("four")),
                openai_message("user", Json::string("five")),
            ]),
        ),
    ]);
    let wire = request(body).unwrap();
    assert_eq!(wire.get("temperature").and_then(Json::as_f64), Some(0.0));
    assert_eq!(
        wire.get("stop_sequences")
            .and_then(Json::as_array)
            .unwrap()
            .len(),
        1
    );
    let messages = wire.get("messages").and_then(Json::as_array).unwrap();
    let marked = |message: &Json| {
        message
            .get("content")
            .and_then(Json::as_array)
            .and_then(|blocks| blocks.last())
            .is_some_and(|block| block.get("cache_control").is_some())
    };
    assert!(marked(&messages[2]));
    assert!(marked(&messages[4]));
}

#[test]
fn round_trip_with_anthropic_client_conversion() {
    // A native Anthropic client body converted to OpenAI by intake must
    // translate back into an equivalent Anthropic body.
    let native = Json::parse(
        br#"{"model":"claude-test","max_tokens":32,"system":"be brief","messages":[{"role":"user","content":[{"type":"text","text":"hi"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}}]},{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"find","input":{"q":"x"}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"found"}]}],"tools":[{"name":"find","description":"d","input_schema":{"type":"object"}}]}"#,
    )
    .unwrap();
    let (_, converted) =
        anthropic_openai::to_upstream_openai(ClientShape::Anthropic, Some(native)).unwrap();
    let wire = anthropic_chat_request(
        "claude-test",
        converted.as_ref().expect("converted body"),
        32,
    )
    .unwrap();
    assert_eq!(
        wire.get("system").and_then(Json::as_array).unwrap()[0]
            .get("text")
            .and_then(Json::as_str),
        Some("be brief")
    );
    let encoded = wire.encode();
    assert!(encoded.contains("\"tool_use\""));
    assert!(encoded.contains("\"tool_result\""));
    assert!(encoded.contains("\"base64\""));
    assert!(encoded.contains("\"input_schema\""));
}
