use super::*;

pub(crate) fn tool_use_blocks(tool_calls: Option<&Json>) -> Vec<Json> {
    tool_calls
        .and_then(Json::as_array)
        .map(|calls| {
            calls
                .iter()
                .filter_map(|call| {
                    let function = call.get("function").unwrap_or(call);
                    let arguments = function
                        .get("arguments")
                        .and_then(Json::as_str)
                        .unwrap_or("{}");
                    let input = Json::parse(arguments.as_bytes()).ok()?;
                    if !matches!(input, Json::Object(_)) {
                        return None;
                    }
                    Some(object([
                        ("type", Json::string("tool_use")),
                        (
                            "id",
                            Json::string(call.get("id").and_then(Json::as_str).unwrap_or_default()),
                        ),
                        (
                            "name",
                            Json::string(
                                function
                                    .get("name")
                                    .and_then(Json::as_str)
                                    .unwrap_or_default(),
                            ),
                        ),
                        ("input", input),
                    ]))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn anthropic_usage(usage: Option<&Json>) -> Json {
    let input = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(Json::as_u64)
        .unwrap_or(0);
    let output = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(Json::as_u64)
        .unwrap_or(0);
    object([
        ("input_tokens", Json::number(input)),
        ("output_tokens", Json::number(output)),
    ])
}

/// Build a non-streaming Anthropic message from OpenAI-shaped parts.
pub(crate) fn anthropic_message(
    id: &str,
    model: &str,
    text: &str,
    tool_calls: Option<&Json>,
    usage: Option<&Json>,
    finish_reason: &str,
) -> Json {
    if let Some(error) = conversion_error(text, tool_calls, finish_reason) {
        return error;
    }
    let mut content = Vec::new();
    if !text.is_empty() {
        content.push(object([
            ("type", Json::string("text")),
            ("text", Json::string(text)),
        ]));
    }
    let tools = tool_use_blocks(tool_calls);
    let has_tools = !tools.is_empty();
    content.extend(tools);
    object([
        ("id", Json::string(id)),
        ("type", Json::string("message")),
        ("role", Json::string("assistant")),
        ("model", Json::string(model)),
        ("content", Json::Array(content)),
        (
            "stop_reason",
            Json::string(stop_reason(finish_reason, has_tools)),
        ),
        ("usage", anthropic_usage(usage)),
    ])
}

/// Do not fabricate executable tool input or turn failed terminals into end_turn.
pub(super) fn conversion_error(
    text: &str,
    tool_calls: Option<&Json>,
    finish: &str,
) -> Option<Json> {
    let failure = match finish {
        "stop" | "tool_calls" | "length" | "max_output_tokens" => None,
        "content_filter" => Some((
            "invalid_request_error",
            "upstream content filter rejected the response",
        )),
        _ => Some((
            "api_error",
            "upstream response ended with an unsuccessful terminal",
        )),
    };
    let invalid_tools = tool_calls.and_then(Json::as_array).is_some_and(|calls| {
        calls.iter().any(|call| {
            let function = call.get("function").unwrap_or(call);
            let arguments = function.get("arguments").and_then(Json::as_str);
            !arguments
                .is_some_and(|value| matches!(Json::parse(value.as_bytes()), Ok(Json::Object(_))))
        })
    });
    let (kind, message) = failure.or_else(|| {
        (invalid_tools && !(matches!(finish, "length" | "max_output_tokens") && !text.is_empty()))
            .then_some((
                "api_error",
                "upstream tool arguments were incomplete or invalid JSON",
            ))
    })?;
    Some(object([
        ("type", Json::string("error")),
        (
            "error",
            object([
                ("type", Json::string(kind)),
                (
                    "code",
                    Json::string(if finish == "content_filter" {
                        "content_policy_violation"
                    } else {
                        "upstream_response_incomplete"
                    }),
                ),
                ("message", Json::string(message)),
            ]),
        ),
    ]))
}

pub(super) fn stop_reason(finish: &str, has_tools: bool) -> &'static str {
    if matches!(finish, "length" | "max_output_tokens") {
        "max_tokens"
    } else if has_tools {
        "tool_use"
    } else {
        "end_turn"
    }
}
