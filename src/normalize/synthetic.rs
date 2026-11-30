use crate::*;

// Synthetic SSE for aggregated (non-streaming) upstreams — including tool_calls,
// so streaming clients that use tools receive chat.completion.chunk events, not JSON.
#[allow(clippy::too_many_arguments)]
pub(crate) fn synthetic_stream(
    shape: ClientShape,
    id: &str,
    model: &str,
    text: &str,
    refusal: Option<&str>,
    tool_calls: Option<&Json>,
    reasoning_details: Option<&Json>,
    usage: Option<&Json>,
    finish_reason: &str,
) -> HttpResponse {
    // Streaming clients that use tools need tool_calls as SSE chunks, not a JSON body.
    if !matches!(shape, ClientShape::Anthropic | ClientShape::OpenAiResponses)
        && let Some(calls) = tool_calls
            .and_then(Json::as_array)
            .filter(|calls| !calls.is_empty())
    {
        let indexed = calls
            .iter()
            .enumerate()
            .map(|(index, call)| {
                let mut fields = call.as_object().cloned().unwrap_or_default();
                fields.insert("index".to_string(), Json::number(index as u64));
                Json::Object(fields)
            })
            .collect::<Vec<_>>();
        let chunk = |delta: Json, finish: Json| {
            object([
                ("id", Json::string(id)),
                ("object", Json::string("chat.completion.chunk")),
                ("model", Json::string(model)),
                (
                    "choices",
                    Json::Array(vec![object([
                        ("index", Json::number(0)),
                        ("delta", delta),
                        ("finish_reason", finish),
                    ])]),
                ),
            ])
            .encode()
        };
        let mut delta = Json::object();
        delta.insert("role".to_string(), Json::string("assistant"));
        delta.insert("tool_calls".to_string(), Json::Array(indexed));
        if !text.is_empty() {
            delta.insert("content".to_string(), Json::string(text));
        }
        if let Some(refusal) = refusal {
            delta.insert("refusal".to_string(), Json::string(refusal));
        }
        if let Some(details) = reasoning_details {
            delta.insert("reasoning_details".to_string(), details.clone());
        }
        let first = chunk(Json::Object(delta), Json::Null);
        let last = chunk(object([] as [(&str, Json); 0]), Json::string(finish_reason));
        let mut body = format!("data: {first}\n\ndata: {last}\n\n");
        append_chat_usage(&mut body, id, model, usage);
        body.push_str("data: [DONE]\n\n");
        return HttpResponse::text(200, "text/event-stream", body.into_bytes());
    }
    let mut body = match shape {
        ClientShape::Anthropic => anthropic_openai::anthropic_stream(
            id,
            model,
            &anthropic_text_with_refusal(text, refusal),
            tool_calls,
            usage,
            finish_reason,
        ),
        ClientShape::OpenAiResponses => {
            let response = responses_from_parts(
                id,
                model,
                text,
                refusal,
                tool_calls,
                reasoning_details,
                usage,
                finish_reason,
            );
            return responses_stream_from_buffered(&response, id, model);
        }
        _ => {
            let mut delta = Json::object();
            delta.insert("content".into(), Json::string(text));
            if let Some(refusal) = refusal {
                delta.insert("refusal".into(), Json::string(refusal));
            }
            if let Some(reasoning) = reasoning_details {
                delta.insert("reasoning_details".into(), reasoning.clone());
            }
            let event = object([
                ("id", Json::string(id)),
                ("object", Json::string("chat.completion.chunk")),
                ("model", Json::string(model)),
                (
                    "choices",
                    Json::Array(vec![object([
                        ("index", Json::number(0)),
                        ("delta", Json::Object(delta)),
                        ("finish_reason", Json::string(finish_reason)),
                    ])]),
                ),
            ]);
            format!("data: {}\n\ndata: [DONE]\n\n", event.encode())
        }
    };
    if !matches!(shape, ClientShape::Anthropic | ClientShape::OpenAiResponses) {
        body = body.trim_end_matches("data: [DONE]\n\n").to_string();
        append_chat_usage(&mut body, id, model, usage);
        body.push_str("data: [DONE]\n\n");
    }
    HttpResponse::text(200, "text/event-stream", body.into_bytes())
}

pub(crate) fn anthropic_text_with_refusal(text: &str, refusal: Option<&str>) -> String {
    match refusal.filter(|value| !value.is_empty()) {
        Some(refusal) if text.is_empty() => refusal.to_string(),
        Some(refusal) => format!("{text}\n\n{refusal}"),
        None => text.to_string(),
    }
}

fn append_chat_usage(body: &mut String, id: &str, model: &str, usage: Option<&Json>) {
    if let Some(usage) = usage {
        let event = object([
            ("id", Json::string(id)),
            ("object", Json::string("chat.completion.chunk")),
            ("model", Json::string(model)),
            ("choices", Json::Array(Vec::new())),
            ("usage", usage.clone()),
        ]);
        body.push_str(&format!("data: {}\n\n", event.encode()));
    }
}

/// Convert adapter parts without claiming a truncated or failed turn completed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn responses_from_parts(
    id: &str,
    model: &str,
    text: &str,
    refusal: Option<&str>,
    tools: Option<&Json>,
    reasoning: Option<&Json>,
    usage: Option<&Json>,
    finish: &str,
) -> Json {
    let mut output = Vec::new();
    if !text.is_empty() || refusal.is_some() {
        let mut content = Vec::new();
        if !text.is_empty() {
            content.push(object([
                ("type", Json::string("output_text")),
                ("text", Json::string(text)),
            ]));
        }
        if let Some(refusal) = refusal {
            content.push(object([
                ("type", Json::string("refusal")),
                ("refusal", Json::string(refusal)),
            ]));
        }
        output.push(object([
            ("id", Json::string(format!("{id}_message"))),
            ("type", Json::string("message")),
            ("role", Json::string("assistant")),
            (
                "status",
                Json::string(if matches!(finish, "stop" | "tool_calls") {
                    "completed"
                } else {
                    "incomplete"
                }),
            ),
            ("content", Json::Array(content)),
        ]));
    }
    for (index, tool) in tools
        .and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let function = tool.get("function").unwrap_or(tool);
        output.push(object([
            ("id", Json::string(format!("{id}_tool_{index}"))),
            ("type", Json::string("function_call")),
            (
                "status",
                Json::string(if matches!(finish, "stop" | "tool_calls") {
                    "completed"
                } else {
                    "incomplete"
                }),
            ),
            ("call_id", tool.get("id").cloned().unwrap_or(Json::Null)),
            ("name", function.get("name").cloned().unwrap_or(Json::Null)),
            (
                "arguments",
                function.get("arguments").cloned().unwrap_or(Json::Null),
            ),
        ]));
    }
    let mut fields = vec![
        ("id", Json::string(id)),
        ("object", Json::string("response")),
        ("model", Json::string(model)),
        ("output", Json::Array(output)),
        ("output_text", Json::string(text)),
        (
            "status",
            Json::string(match finish {
                "length" | "max_output_tokens" | "content_filter" => "incomplete",
                "stop" | "tool_calls" => "completed",
                _ => "failed",
            }),
        ),
    ];
    if matches!(finish, "length" | "max_output_tokens" | "content_filter") {
        fields.push((
            "incomplete_details",
            object([(
                "reason",
                Json::string(if finish == "content_filter" {
                    "content_filter"
                } else {
                    "max_output_tokens"
                }),
            )]),
        ));
    } else if !matches!(finish, "stop" | "tool_calls") {
        fields.push((
            "error",
            object([
                ("code", Json::string("upstream_response_failed")),
                (
                    "message",
                    Json::string(format!("upstream terminal: {finish}")),
                ),
            ]),
        ));
    }
    if let Some(usage) = usage {
        let mut converted = Json::object();
        for (source, target) in [
            ("prompt_tokens", "input_tokens"),
            ("completion_tokens", "output_tokens"),
            ("total_tokens", "total_tokens"),
            ("prompt_tokens_details", "input_tokens_details"),
            ("completion_tokens_details", "output_tokens_details"),
        ] {
            if let Some(value) = usage.get(source) {
                converted.insert(target.into(), value.clone());
            }
        }
        fields.push(("usage", Json::Object(converted)));
    }
    if let Some(reasoning) = reasoning {
        fields.push(("reasoning_details", reasoning.clone()));
    }
    object(fields)
}

/// Turn a complete Responses object from a buffered-only route into protocol-valid
/// Responses SSE without discarding output items such as function calls.
pub(crate) fn responses_stream_from_buffered(
    response: &Json,
    fallback_id: &str,
    model: &str,
) -> HttpResponse {
    let mut complete = response.clone();
    if !matches!(complete, Json::Object(_)) {
        complete = Json::Object(Json::object());
    }
    let id = complete
        .get("id")
        .and_then(Json::as_str)
        .unwrap_or(fallback_id)
        .to_string();
    if let Json::Object(fields) = &mut complete {
        fields
            .entry("id".to_string())
            .or_insert_with(|| Json::string(&id));
        fields
            .entry("object".to_string())
            .or_insert_with(|| Json::string("response"));
        fields
            .entry("status".to_string())
            .or_insert_with(|| Json::string("completed"));
        fields
            .entry("model".to_string())
            .or_insert_with(|| Json::string(model));
    }
    let mut output = complete
        .get("output")
        .and_then(Json::as_array)
        .map(|values| values.to_vec())
        .unwrap_or_default();
    if output.is_empty()
        && let Some(text) = complete.get("output_text").and_then(Json::as_str)
    {
        output.push(object([
            ("id", Json::string(format!("{id}_message"))),
            ("type", Json::string("message")),
            ("role", Json::string("assistant")),
            (
                "content",
                Json::Array(vec![object([
                    ("type", Json::string("output_text")),
                    ("text", Json::string(text)),
                ])]),
            ),
        ]));
        if let Json::Object(fields) = &mut complete {
            fields.insert("output".to_string(), Json::Array(output.clone()));
        }
    }
    let mut body = String::new();
    for (index, item) in output.iter().enumerate() {
        append_responses_event(
            &mut body,
            "response.output_item.added",
            object([
                ("type", Json::string("response.output_item.added")),
                ("output_index", Json::number(index as u64)),
                ("item", item.clone()),
            ]),
        );
        if item.get("type").and_then(Json::as_str) == Some("message") {
            for (content_index, part) in item
                .get("content")
                .and_then(Json::as_array)
                .unwrap_or(&[])
                .iter()
                .enumerate()
            {
                if let Some(text) = part.get("text").and_then(Json::as_str) {
                    append_responses_event(
                        &mut body,
                        "response.output_text.delta",
                        object([
                            ("type", Json::string("response.output_text.delta")),
                            ("output_index", Json::number(index as u64)),
                            ("content_index", Json::number(content_index as u64)),
                            ("delta", Json::string(text)),
                        ]),
                    );
                }
            }
        }
        append_responses_event(
            &mut body,
            "response.output_item.done",
            object([
                ("type", Json::string("response.output_item.done")),
                ("output_index", Json::number(index as u64)),
                ("item", item.clone()),
            ]),
        );
    }
    let terminal_type = match complete.get("status").and_then(Json::as_str) {
        Some("incomplete") => "response.incomplete",
        Some("failed") => "response.failed",
        _ => "response.completed",
    };
    append_responses_event(
        &mut body,
        terminal_type,
        object([
            ("type", Json::string(terminal_type)),
            ("response", complete),
        ]),
    );
    HttpResponse::text(200, "text/event-stream", body.into_bytes())
}

fn append_responses_event(body: &mut String, event: &str, value: Json) {
    body.push_str("event: ");
    body.push_str(event);
    body.push_str("\ndata: ");
    body.push_str(&value.encode());
    body.push_str("\n\n");
}

#[cfg(test)]
mod tests;
