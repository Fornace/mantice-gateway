use super::*;

fn responses_user(text: &str) -> Json {
    object([
        ("role", Json::string("user")),
        (
            "content",
            Json::Array(vec![object([
                ("type", Json::string("input_text")),
                ("text", Json::string(text)),
            ])]),
        ),
    ])
}

fn responses_inspection(id: &str, base64_len: usize) -> Json {
    let data = format!("data:image/png;base64,{}", "A".repeat(base64_len));
    object([
        ("role", Json::string("user")),
        (
            "content",
            Json::Array(vec![
                object([
                    ("type", Json::string("input_text")),
                    (
                        "text",
                        Json::string(format!("Explicit inspection {id} asset-1. {{}}")),
                    ),
                ]),
                object([
                    ("type", Json::string("input_image")),
                    ("image_url", Json::string(data)),
                ]),
            ]),
        ),
    ])
}

#[test]
fn large_base64_images_do_not_trigger_proactive_context_diet() {
    // 5 MB base64 image (~1.25M raw bytes/4) with small text must NOT exceed a 1_050_000 token ceiling.
    let mut body = object([
        ("model", Json::string("gpt-6-astra")),
        (
            "input",
            Json::Array(vec![
                responses_user("first question"),
                object([
                    ("type", Json::string("function_call")),
                    ("call_id", Json::string("call_1")),
                    ("name", Json::string("bash")),
                    ("arguments", Json::string("{}")),
                ]),
                object([
                    ("type", Json::string("function_call_output")),
                    ("call_id", Json::string("call_1")),
                    ("output", Json::string("x".repeat(4_000))),
                ]),
                responses_user("second question"),
                responses_inspection("insp-1", 5_000_000),
            ]),
        ),
    ]);
    assert!(fit_input(&mut body, 1_050_000, 0).is_none());
    assert!(estimate_json_tokens(&body) < 10_000);
}

#[test]
fn chat_anthropic_and_gemini_base64_media_are_discounted() {
    let payload = "B".repeat(2_000_000);
    let chat = object([(
        "messages",
        Json::Array(vec![object([
            ("role", Json::string("user")),
            (
                "content",
                Json::Array(vec![object([
                    ("type", Json::string("image_url")),
                    (
                        "image_url",
                        object([(
                            "url",
                            Json::string(format!("data:image/png;base64,{payload}")),
                        )]),
                    ),
                ])]),
            ),
        ])]),
    )]);
    let anthropic = object([(
        "messages",
        Json::Array(vec![object([
            ("role", Json::string("user")),
            (
                "content",
                Json::Array(vec![object([
                    ("type", Json::string("tool_result")),
                    (
                        "content",
                        Json::Array(vec![object([
                            ("type", Json::string("image")),
                            (
                                "source",
                                object([
                                    ("type", Json::string("base64")),
                                    ("media_type", Json::string("image/png")),
                                    ("data", Json::string(payload.clone())),
                                ]),
                            ),
                        ])]),
                    ),
                ])]),
            ),
        ])]),
    )]);
    let gemini = object([(
        "contents",
        Json::Array(vec![object([(
            "parts",
            Json::Array(vec![object([(
                "inlineData",
                object([
                    ("mimeType", Json::string("image/png")),
                    ("data", Json::string(payload)),
                ]),
            )])]),
        )])]),
    )]);
    assert!(estimate_json_tokens(&chat) < 5_000);
    assert!(estimate_json_tokens(&anthropic) < 5_000);
    assert!(estimate_json_tokens(&gemini) < 5_000);
}

#[test]
fn genuine_text_overflow_with_image_still_triggers_context_diet() {
    let mut body = object([(
        "input",
        Json::Array(vec![
            responses_user("turn 1"),
            object([
                ("type", Json::string("function_call")),
                ("call_id", Json::string("call_old")),
                ("name", Json::string("read")),
                ("arguments", Json::string("{}")),
            ]),
            object([
                ("type", Json::string("function_call_output")),
                ("call_id", Json::string("call_old")),
                ("output", Json::string("text ".repeat(20_000))),
            ]),
            responses_user("turn 2"),
            responses_user("turn 3"),
            responses_inspection("insp-active", 500_000),
        ]),
    )]);
    let report = fit_input(&mut body, 10_000, 0).expect("genuine text overflow should diet");
    assert_eq!(report.tool_pairs_removed, 1);
    // Active trailing inspection image is after boundary() and stays intact.
    let items = body.get("input").and_then(Json::as_array).unwrap();
    let last = items.last().unwrap();
    let parts = last.get("content").and_then(Json::as_array).unwrap();
    assert_eq!(
        parts[1].get("type").and_then(Json::as_str),
        Some("input_image")
    );
}

#[test]
fn explicit_inspection_envelope_is_not_counted_as_human_turn_and_old_one_prunes_valid_responses() {
    let mut body = object([(
        "input",
        Json::Array(vec![
            responses_user("turn 1"),
            responses_inspection("insp-old", 20_000),
            responses_user("turn 2"),
            object([
                ("type", Json::string("function_call")),
                ("call_id", Json::string("call_keep")),
                ("name", Json::string("bash")),
                ("arguments", Json::string("{}")),
            ]),
            object([
                ("type", Json::string("function_call_output")),
                ("call_id", Json::string("call_keep")),
                ("output", Json::string("keep-me ".repeat(200))),
            ]),
            responses_user("turn 3"),
            responses_inspection("insp-tail", 20_000),
        ]),
    )]);
    let report = fit_input(&mut body, 500, 0).expect("diet should run");
    assert_eq!(report.tool_pairs_removed, 0);
    assert_eq!(report.results_clipped, 1);
    let items = body.get("input").and_then(Json::as_array).unwrap();
    // Turn 2's tool pair was preserved because insp-tail did not shift boundary() past turn 2.
    assert!(
        items
            .iter()
            .any(|item| item.get("call_id").and_then(Json::as_str) == Some("call_keep"))
    );
    // Old inspection (turn 1) was pruned to valid Responses input_text array.
    let pruned = items[1].get("content").and_then(Json::as_array).unwrap();
    assert_eq!(
        pruned[0].get("type").and_then(Json::as_str),
        Some("input_text")
    );
}
