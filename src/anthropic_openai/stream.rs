use super::*;

pub(crate) fn sse(event: &str, data: Json) -> String {
    format!("event: {event}\ndata: {}\n\n", data.encode())
}

/// Build an Anthropic streaming SSE body (message_start .. message_stop) from OpenAI parts,
/// emitting text and tool_use content blocks (input_json_delta) the Anthropic SDK reconstructs.
pub(crate) fn anthropic_stream(
    id: &str,
    model: &str,
    text: &str,
    tool_calls: Option<&Json>,
    usage: Option<&Json>,
    finish_reason: &str,
) -> String {
    if let Some(error) = conversion_error(text, tool_calls, finish_reason) {
        return sse("error", error);
    }
    let mut out = String::new();
    out.push_str(&sse(
        "message_start",
        object([
            ("type", Json::string("message_start")),
            (
                "message",
                object([
                    ("id", Json::string(id)),
                    ("type", Json::string("message")),
                    ("role", Json::string("assistant")),
                    ("model", Json::string(model)),
                    ("content", Json::Array(Vec::new())),
                    ("stop_reason", Json::Null),
                    ("usage", anthropic_usage(usage)),
                ]),
            ),
        ]),
    ));
    let mut index = 0u64;
    if !text.is_empty() {
        out.push_str(&sse(
            "content_block_start",
            object([
                ("type", Json::string("content_block_start")),
                ("index", Json::number(index)),
                (
                    "content_block",
                    object([("type", Json::string("text")), ("text", Json::string(""))]),
                ),
            ]),
        ));
        out.push_str(&sse(
            "content_block_delta",
            object([
                ("type", Json::string("content_block_delta")),
                ("index", Json::number(index)),
                (
                    "delta",
                    object([
                        ("type", Json::string("text_delta")),
                        ("text", Json::string(text)),
                    ]),
                ),
            ]),
        ));
        out.push_str(&sse(
            "content_block_stop",
            object([
                ("type", Json::string("content_block_stop")),
                ("index", Json::number(index)),
            ]),
        ));
        index += 1;
    }
    let tools = tool_use_blocks(tool_calls);
    let has_tools = !tools.is_empty();
    for tool in &tools {
        out.push_str(&sse(
            "content_block_start",
            object([
                ("type", Json::string("content_block_start")),
                ("index", Json::number(index)),
                (
                    "content_block",
                    object([
                        ("type", Json::string("tool_use")),
                        (
                            "id",
                            tool.get("id").cloned().unwrap_or_else(|| Json::string("")),
                        ),
                        (
                            "name",
                            tool.get("name")
                                .cloned()
                                .unwrap_or_else(|| Json::string("")),
                        ),
                        ("input", empty_object()),
                    ]),
                ),
            ]),
        ));
        let partial = tool
            .get("input")
            .cloned()
            .unwrap_or_else(empty_object)
            .encode();
        out.push_str(&sse(
            "content_block_delta",
            object([
                ("type", Json::string("content_block_delta")),
                ("index", Json::number(index)),
                (
                    "delta",
                    object([
                        ("type", Json::string("input_json_delta")),
                        ("partial_json", Json::string(partial)),
                    ]),
                ),
            ]),
        ));
        out.push_str(&sse(
            "content_block_stop",
            object([
                ("type", Json::string("content_block_stop")),
                ("index", Json::number(index)),
            ]),
        ));
        index += 1;
    }
    out.push_str(&sse(
        "message_delta",
        object([
            ("type", Json::string("message_delta")),
            (
                "delta",
                object([
                    (
                        "stop_reason",
                        Json::string(stop_reason(finish_reason, has_tools)),
                    ),
                    ("stop_sequence", Json::Null),
                ]),
            ),
            ("usage", anthropic_usage(usage)),
        ]),
    ));
    out.push_str(&sse(
        "message_stop",
        object([("type", Json::string("message_stop"))]),
    ));
    out
}
