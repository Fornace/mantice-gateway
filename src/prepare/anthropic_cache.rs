//! Anthropic prompt-cache breakpoint placement, shared by the direct,
//! translated and batch request builders.
use crate::*;

/// Mark the last content block of `blocks` with an ephemeral cache breakpoint.
pub(crate) fn mark_last_block(blocks: &mut [Json]) {
    if let Some(Json::Object(block)) = blocks.last_mut()
        && !block.contains_key("cache_control")
    {
        block.insert(
            "cache_control".to_string(),
            object([("type", Json::string("ephemeral"))]),
        );
    }
}

/// Mark the block that ends a message boundary: the last tool_result block
/// when the turn carries tool results (follow-up text may merge after
/// them), else the last block. Keeping the marker on the tool_result keeps
/// the shared history byte-stable when later turns append content after
/// the results instead of moving the breakpoint onto the new tail.
pub(crate) fn mark_boundary_block(blocks: &mut [Json]) {
    let index = blocks
        .iter()
        .rposition(|block| block.get("type").and_then(Json::as_str) == Some("tool_result"))
        .unwrap_or(blocks.len().saturating_sub(1));
    if let Some(Json::Object(block)) = blocks.get_mut(index)
        && !block.contains_key("cache_control")
    {
        block.insert(
            "cache_control".to_string(),
            object([("type", Json::string("ephemeral"))]),
        );
    }
}

pub(crate) fn blocks_with_breakpoint(text: &str) -> Vec<Json> {
    vec![object([
        ("type", Json::string("text")),
        ("text", Json::string(text)),
        (
            "cache_control",
            object([("type", Json::string("ephemeral"))]),
        ),
    ])]
}

/// Anthropic caches only at explicit `cache_control` breakpoints, at most four
/// per request. Place them on the stable prefix: the last system block, the
/// last tool definition, and the final two message boundaries. Short prompts
/// under the minimum cacheable length ignore breakpoints, so marking is always
/// safe. Bodies the client already marked stay untouched.
pub(crate) fn apply_cache_breakpoints(body: &mut Json, force: bool) {
    let Json::Object(fields) = body else {
        return;
    };
    let already_marked = fields
        .values()
        .any(|value| value.encode().contains("\"cache_control\""));
    if !force && already_marked {
        return;
    }
    let mut spent = 0;
    if let Some(Json::Array(system)) = fields.get_mut("system") {
        if !system.is_empty() {
            mark_last_block(system);
            spent += 1;
        }
    }
    if let Some(Json::Array(tools)) = fields.get_mut("tools") {
        if !tools.is_empty() && spent < 4 {
            mark_last_block(tools);
            spent += 1;
        }
    }
    if let Some(Json::Array(messages)) = fields.get_mut("messages") {
        let len = messages.len();
        // Full-history replay appends two messages per turn (assistant reply,
        // new user turn). A request reads cache at its own breakpoints, so the
        // chain needs one breakpoint at len-3 (the previous request's last
        // message, two appends back) to read its deepest write, and one at
        // len-1 to write the segment the next request will read. Short
        // conversations mark whichever of these boundaries exist.
        for index in [len.saturating_sub(3), len.saturating_sub(1)] {
            if index >= len || spent >= 4 {
                continue;
            }
            if let Some(Json::Object(message)) = messages.get_mut(index) {
                match message.get_mut("content") {
                    Some(Json::Array(blocks)) if !blocks.is_empty() => {
                        mark_boundary_block(blocks);
                        spent += 1;
                    }
                    // Boundary messages become block arrays so the growing
                    // conversation tail carries movable breakpoints: the
                    // previous turn's last boundary stays marked next turn,
                    // which turns prefix cache into conversation cache
                    // instead of system-only cache.
                    Some(Json::String(text)) => {
                        let blocks = blocks_with_breakpoint(text);
                        message.insert("content".to_string(), Json::Array(blocks));
                        spent += 1;
                    }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use crate::anthropic_chat::anthropic_chat_request;

    fn marked(value: &Json) -> bool {
        value.get("cache_control").is_some()
    }

    fn last_block_content(message: &Json) -> Option<&Json> {
        message
            .get("content")
            .and_then(Json::as_array)
            .and_then(|blocks| blocks.last())
    }

    #[test]
    fn translated_turn_n_breakpoint_survives_turn_n_plus_1() {
        let translate = |messages: &[(&str, &str)]| {
            anthropic_chat_request(
                "claude",
                &object([(
                    "messages",
                    Json::Array(
                        messages
                            .iter()
                            .map(|(role, content)| {
                                object([
                                    ("role", Json::string(*role)),
                                    ("content", Json::string(*content)),
                                ])
                            })
                            .collect(),
                    ),
                )]),
                64,
            )
            .unwrap()
        };
        let turn1 = translate(&[("system", "sys"), ("user", "first")]);
        let turn2 = translate(&[
            ("system", "sys"),
            ("user", "first"),
            ("assistant", "answer"),
            ("user", "second"),
        ]);
        // System breakpoint present in both.
        for request in [&turn1, &turn2] {
            let system = request.get("system").and_then(Json::as_array).unwrap();
            assert!(marked(system.last().unwrap()));
        }
        // Turn 1 marks its final message; turn 2 keeps that boundary marked
        // (now second-to-last) and adds one on its new final message.
        let t1_messages = turn1.get("messages").and_then(Json::as_array).unwrap();
        assert!(marked(last_block_content(&t1_messages[0]).unwrap()));
        let t2_messages = turn2.get("messages").and_then(Json::as_array).unwrap();
        assert!(marked(last_block_content(&t2_messages[0]).unwrap()));
        assert!(marked(last_block_content(&t2_messages[2]).unwrap()));
    }

    #[test]
    fn direct_bodies_with_existing_markers_stay_untouched() {
        let mut body = Json::parse(
            br#"{"model":"claude","max_tokens":16,"system":[{"type":"text","text":"s","cache_control":{"type":"ephemeral"}}],"messages":[{"role":"user","content":[{"type":"text","text":"hi"}]}]}"#,
        )
        .unwrap();
        apply_cache_breakpoints(&mut body, false);
        let messages = body.get("messages").and_then(Json::as_array).unwrap();
        let block = last_block_content(&messages[0]).unwrap();
        assert!(!marked(block));
    }

    #[test]
    #[ignore = "real-path manual check: set MANTICE_ANTHROPIC_LIVE_KEY and run with --ignored"]
    fn live_anthropic_writes_then_reads_prompt_cache() {
        let Ok(key) = std::env::var("MANTICE_ANTHROPIC_LIVE_KEY") else {
            eprintln!("skipping: MANTICE_ANTHROPIC_LIVE_KEY not set");
            return;
        };
        let config = ProviderConfig {
            plugin_id: None,
            owner: None,
            id: "live-anthropic".into(),
            name: "Live Anthropic".into(),
            kind: "anthropic".into(),
            protocol: "anthropic".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_kind: "anthropic_key".into(),
            credential: object([("api_key", Json::string(key))]),
            adapters: BTreeMap::new(),
            timeout_ms: 60_000,
            enabled: true,
        };
        let filler = "Prompt-cache chain verification text block. ".repeat(400);
        let body = Json::parse(
            format!(
                "{{\"model\":\"claude-sonnet-4-5\",\"max_tokens\":16,\"messages\":[{{\"role\":\"system\",\"content\":\"{filler}\"}},{{\"role\":\"user\",\"content\":\"Reply with the digit 7 only.\"}}]}}"
            )
            .as_bytes(),
        )
        .unwrap();
        let prepared = prepare_anthropic(
            &config,
            ClientShape::OpenAiChat,
            "claude-sonnet-4-5",
            &body,
            None,
        )
        .unwrap();
        let limits = UpstreamHttpLimits::new(16_384);
        let mut readings = Vec::new();
        for _ in 0..2 {
            let response = curl_request(
                &prepared.method,
                &prepared.url,
                &prepared.headers,
                &prepared.body,
                60_000,
                5_000,
                limits,
            )
            .unwrap();
            assert_eq!(
                response.status,
                200,
                "upstream body: {}",
                String::from_utf8_lossy(&response.body)
            );
            let value = Json::parse(&response.body).unwrap();
            let usage = value.get("usage").unwrap();
            readings.push((
                usage
                    .get("cache_creation_input_tokens")
                    .and_then(Json::as_u64)
                    .unwrap_or(0),
                usage
                    .get("cache_read_input_tokens")
                    .and_then(Json::as_u64)
                    .unwrap_or(0),
            ));
        }
        eprintln!("live cache readings: {readings:?}");
        assert!(readings[0].0 > 0, "first call must create cache");
        assert!(readings[1].1 > 0, "second call must read cache");
    }

    #[test]
    fn direct_unmarked_bodies_get_message_breakpoints() {
        let mut body = Json::parse(
            br#"{"model":"claude","max_tokens":16,"system":"s","messages":[{"role":"user","content":"one"},{"role":"assistant","content":"two"},{"role":"user","content":"three"}]}"#,
        )
        .unwrap();
        apply_cache_breakpoints(&mut body, false);
        let messages = body.get("messages").and_then(Json::as_array).unwrap();
        assert!(marked(last_block_content(&messages[0]).unwrap()));
        assert!(messages[1].get("content").and_then(Json::as_str).is_some());
        assert!(marked(last_block_content(&messages[2]).unwrap()));
        // String system needs no rewrite to carry a breakpoint only when it is
        // already an array; a plain string system stays a string.
        assert_eq!(body.get("system").and_then(Json::as_str), Some("s"));
    }
}
