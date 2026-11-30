use crate::*;

pub(crate) fn legacy_completion_chat_request(model: &str, body: &Json) -> Result<Json, String> {
    let prompt = body
        .get("prompt")
        .ok_or_else(|| "completions prompt is required".to_string())?;
    let prompt = match prompt {
        Json::String(value) => value.clone(),
        Json::Array(values) if values.iter().all(|value| value.as_str().is_some()) => values
            .iter()
            .filter_map(Json::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        value => value.encode(),
    };
    let Json::Object(mut output) = body.clone() else {
        return Err("request body must be an object".to_string());
    };
    for unsupported in [
        "prompt",
        "suffix",
        "echo",
        "best_of",
        "logprobs",
        "reasoning_effort",
    ] {
        output.remove(unsupported);
    }
    output.insert("model".to_string(), Json::string(model));
    output.insert(
        "messages".to_string(),
        Json::Array(vec![object([
            ("role", Json::string("user")),
            ("content", Json::string(prompt)),
        ])]),
    );
    let mut output = Json::Object(output);
    normalize_openai_token_limit(ClientShape::OpenAiChat, model, &mut output);
    Ok(output)
}

pub(crate) fn normalize_legacy_completion_chat_response(
    response: CurlResponse,
    stream_requested: bool,
    model: &str,
) -> HttpResponse {
    if stream_requested
        && response
            .content_type
            .to_ascii_lowercase()
            .contains("text/event-stream")
    {
        return match legacy_completion_stream_from_chat(&response.body, model) {
            Ok(body) => HttpResponse::text(response.status, "text/event-stream", body),
            Err(error) => HttpResponse::error(502, error),
        };
    }
    let parsed = match Json::parse(&response.body) {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(502, format!("invalid upstream JSON: {error}")),
    };
    let legacy = legacy_completion_from_chat(&parsed, model, false);
    if stream_requested {
        let body = format!("data: {}\n\ndata: [DONE]\n\n", legacy.encode());
        HttpResponse::text(response.status, "text/event-stream", body.into_bytes())
    } else {
        HttpResponse::json(response.status, legacy)
    }
}

pub(crate) fn legacy_completion_stream_from_chat(
    body: &[u8],
    model: &str,
) -> Result<Vec<u8>, String> {
    let stream = std::str::from_utf8(body)
        .map_err(|error| format!("invalid upstream event stream: {error}"))?;
    let mut output = String::new();
    let mut saw_data = false;
    for line in stream.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim_start();
        saw_data = true;
        if data == "[DONE]" {
            output.push_str("data: [DONE]\n\n");
            continue;
        }
        let chunk = Json::parse(data.as_bytes())
            .map_err(|error| format!("invalid upstream event JSON: {error}"))?;
        output.push_str("data: ");
        output.push_str(&legacy_completion_from_chat(&chunk, model, true).encode());
        output.push_str("\n\n");
    }
    if !saw_data {
        return Err("upstream event stream contained no data events".to_string());
    }
    Ok(output.into_bytes())
}

pub(crate) fn legacy_completion_from_chat(response: &Json, model: &str, streaming: bool) -> Json {
    let mut output = Json::object();
    output.insert(
        "id".to_string(),
        response
            .get("id")
            .cloned()
            .unwrap_or_else(|| Json::string(format!("cmpl-{}", unix_seconds()))),
    );
    output.insert("object".to_string(), Json::string("text_completion"));
    output.insert(
        "created".to_string(),
        response
            .get("created")
            .cloned()
            .unwrap_or_else(|| Json::number(unix_seconds())),
    );
    output.insert(
        "model".to_string(),
        response
            .get("model")
            .cloned()
            .unwrap_or_else(|| Json::string(model)),
    );
    let choices = response
        .get("choices")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .map(|choice| {
            let content = if streaming {
                choice.get("delta").and_then(|delta| delta.get("content"))
            } else {
                choice
                    .get("message")
                    .and_then(|message| message.get("content"))
            }
            .or_else(|| choice.get("text"));
            let text = match content {
                None | Some(Json::Null) => String::new(),
                Some(content) => json_content_text(content),
            };
            object([
                (
                    "index",
                    choice
                        .get("index")
                        .cloned()
                        .unwrap_or_else(|| Json::number(0)),
                ),
                ("text", Json::string(text)),
                (
                    "logprobs",
                    choice.get("logprobs").cloned().unwrap_or(Json::Null),
                ),
                (
                    "finish_reason",
                    choice.get("finish_reason").cloned().unwrap_or(Json::Null),
                ),
            ])
        })
        .collect();
    output.insert("choices".to_string(), Json::Array(choices));
    if let Some(usage) = response.get("usage") {
        output.insert("usage".to_string(), usage.clone());
    }
    if let Some(fingerprint) = response.get("system_fingerprint") {
        output.insert("system_fingerprint".to_string(), fingerprint.clone());
    }
    Json::Object(output)
}
