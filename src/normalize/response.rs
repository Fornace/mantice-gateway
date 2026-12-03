use crate::*;

/// Native Anthropic requests keep their upstream message body byte-for-byte.
pub(crate) fn native_anthropic_verbatim(response: CurlResponse) -> HttpResponse {
    HttpResponse {
        status: response.status,
        content_type: response.content_type,
        headers: Vec::new(),
        body: response.body,
    }
}

pub(crate) fn normalize_response(
    state: &AppState,
    shape: ClientShape,
    stream_requested: bool,
    prepared: PreparedRequest,
    mut response: CurlResponse,
    model: &str,
) -> HttpResponse {
    // Native Anthropic passthrough: the upstream body is already a valid
    // Anthropic message in the client's own protocol. It returns verbatim
    // with status passthrough; no admin inject is taken (F8) and no gateway
    // body fields are added (F9, gated in outcome.rs on the same predicate).
    if native_anthropic(&prepared, shape) {
        return native_anthropic_verbatim(response);
    }
    // Direct pass-through only when the client shape matches the upstream shape. Anthropic
    // clients were converted to OpenAI upstream, so their responses must be converted back
    // (below) rather than returned verbatim.
    if prepared.direct && !matches!(shape, ClientShape::Anthropic) {
        let api = provider_adapters::upstream_api(&prepared, shape);
        let adapter = prepared
            .adapter
            .clone()
            .unwrap_or_else(provider_adapters::standard);
        response.body = provider_adapters::adapt_response_body(response.body, &adapter, &api);
        // Gemini embeddings arrive in Google's native shape; the direct
        // pass-through below must not leak that to OpenAI clients.
        if shape == ClientShape::Embeddings && prepared.provider_shape == "gemini-embeddings" {
            let parsed = match Json::parse(&response.body) {
                Ok(value) => value,
                Err(error) => {
                    return HttpResponse::error(502, format!("invalid upstream JSON: {error}"));
                }
            };
            return match crate::prepare::gemini_embeddings::openai_response(&parsed, model) {
                Ok(value) => HttpResponse::json(response.status, value),
                Err(error) => HttpResponse::error(502, error),
            };
        }
        if stream_requested && shape == ClientShape::OpenAiResponses {
            let parsed = match Json::parse(&response.body) {
                Ok(value) => value,
                Err(error) => {
                    return HttpResponse::error(502, format!("invalid upstream JSON: {error}"));
                }
            };
            let id = format!(
                "gw-{}-{}",
                unix_seconds(),
                state.request_sequence.fetch_add(1, Ordering::Relaxed)
            );
            return responses_stream_from_buffered(&parsed, &id, model);
        }
        if stream_requested {
            // Buffered OpenAI chat responses fall through to the normalized
            // synthetic-SSE path, which preserves tool calls.
        } else {
            let inject = admin_inject::take(state);
            if let Some(command) = inject {
                if let Some(patched) = append_to_direct_body(&response.body, &command) {
                    return HttpResponse {
                        status: response.status,
                        content_type: "application/json".to_string(),
                        headers: Vec::new(),
                        body: patched.encode().into_bytes(),
                    };
                }
            }
            return HttpResponse {
                status: response.status,
                content_type: response.content_type,
                headers: Vec::new(),
                body: response.body,
            };
        }
    }
    if prepared.legacy_completion_chat_adapter {
        let api = provider_adapters::upstream_api(&prepared, shape);
        let adapter = prepared
            .adapter
            .clone()
            .unwrap_or_else(provider_adapters::standard);
        response.body = provider_adapters::adapt_response_body(response.body, &adapter, &api);
        return normalize_legacy_completion_chat_response(response, stream_requested, model);
    }
    if matches!(
        prepared.provider_shape.as_str(),
        "fal-ideogram-url"
            | "fal-ideogram-b64"
            | "fal-seedream-url"
            | "fal-seedream-b64"
            | "fal-flux3-url"
            | "fal-flux3-b64"
    ) {
        return fal_image_edit_delivery(response, prepared.provider_shape.ends_with("-b64"), model);
    }
    let mut parsed = match Json::parse(&response.body) {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(502, format!("invalid upstream JSON: {error}")),
    };
    // A buffered Responses stream that ended in `response.failed` must surface
    // as a gateway error, never as an empty chat completion.
    if parsed.get("object").and_then(Json::as_str) == Some("response")
        && parsed.get("status").and_then(Json::as_str) == Some("failed")
    {
        let message = parsed
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Json::as_str)
            .unwrap_or("upstream stream failed");
        return HttpResponse::error(502, format!("upstream stream failed: {message}"));
    }
    let api = provider_adapters::upstream_api(&prepared, shape);
    let adapter = prepared.adapter.unwrap_or_else(provider_adapters::standard);
    if prepared.provider_shape != "openai-responses" {
        provider_adapters::adapt_response(&mut parsed, &adapter, &api);
    }
    // An Anthropic upstream message must feed the shared extraction as an
    // OpenAI completion: tool_use blocks become tool_calls and stop_reason
    // tool_use becomes finish_reason tool_calls instead of defaulting to stop.
    // After the swap the body speaks OpenAI, so text extraction must not
    // dispatch on the anthropic provider_shape anymore.
    if let Some(payload) =
        plugin::active_plugin().response_payload(&prepared.provider_shape, &parsed)
    {
        parsed = match payload {
            Ok(value) => value,
            Err(error) => return HttpResponse::error(502, error),
        };
    }
    let mut text_shape = plugin::active_plugin()
        .response_shape(&prepared.provider_shape)
        .unwrap_or(&prepared.provider_shape);
    if prepared.provider_shape == "anthropic" && anthropic_response::is_anthropic_message(&parsed) {
        parsed = anthropic_response::to_chat_completion(&parsed, model);
        text_shape = "openai";
    }
    if matches!(shape, ClientShape::ImageGeneration | ClientShape::ImageEdit)
        && prepared.provider_shape == "gemini-image"
    {
        return match gemini_images::openai_response(&parsed) {
            Ok(value) => HttpResponse::json(response.status, value),
            Err(error) => gemini_images::failed_response(&parsed, &error),
        };
    }
    if shape == ClientShape::ImageEdit && prepared.provider_shape == "fal-media" {
        return match image_edit(&parsed) {
            Ok(value) => HttpResponse::json(response.status, value),
            Err(error) => HttpResponse::error(502, error),
        };
    }
    if shape == ClientShape::AudioTranscription && prepared.provider_shape == "fal-media" {
        return match transcription(&parsed) {
            Ok(value) => HttpResponse::json(response.status, value),
            Err(error) => HttpResponse::error(502, error),
        };
    }
    if parsed
        .get("choices")
        .and_then(Json::as_array)
        .is_some_and(|v| v.len() > 1)
    {
        adapter_warnings::note(
            "response adapter returned the first choice; additional choices omitted",
        );
    }
    let response_model = parsed
        .get("modelVersion")
        .and_then(Json::as_str)
        .unwrap_or(model)
        .to_string();
    let refusal = parsed
        .get("choices")
        .and_then(Json::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("refusal"))
        .and_then(Json::as_str);
    let mut text = extract_response_text(text_shape, &parsed);
    if let Some(inject) = admin_inject::take(state) {
        text.push_str("\n\n");
        text.push_str(&inject);
    }
    // Preserve native tool calls and usage so Pi can continue agent turns.
    let gemini_shape = text_shape == "gemini";
    let reasoning_details = if gemini_shape {
        super::gemini::reasoning_details(&parsed)
    } else {
        None
    };
    let tool_calls = if gemini_shape {
        super::gemini::tool_calls(&parsed)
    } else {
        parsed
            .get("choices")
            .and_then(Json::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("message"))
            .and_then(|message| message.get("tool_calls"))
            .filter(|calls| calls.as_array().is_some_and(|calls| !calls.is_empty()))
            .cloned()
    };
    let usage = if gemini_shape {
        super::gemini::usage(&parsed)
    } else {
        parsed.get("usage").cloned()
    };
    let finish_reason = if gemini_shape {
        super::gemini::finish_reason(&parsed, tool_calls.is_some())
    } else {
        parsed
            .get("choices")
            .and_then(Json::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("finish_reason"))
            .and_then(Json::as_str)
            .unwrap_or(if tool_calls.is_some() {
                "tool_calls"
            } else {
                "stop"
            })
    };
    let id = format!(
        "gw-{}-{}",
        unix_seconds(),
        state.request_sequence.fetch_add(1, Ordering::Relaxed)
    );
    if stream_requested {
        return synthetic_stream(
            shape,
            &id,
            &response_model,
            &text,
            refusal,
            tool_calls.as_ref(),
            reasoning_details.as_ref(),
            usage.as_ref(),
            finish_reason,
        );
    }
    match shape {
        ClientShape::OpenAiChat => {
            let mut message = vec![("role", Json::string("assistant"))];
            message.push((
                "content",
                if text.is_empty() && tool_calls.is_some() {
                    Json::Null
                } else {
                    Json::string(text.clone())
                },
            ));
            if let Some(refusal) = refusal {
                message.push(("refusal", Json::string(refusal)));
            }
            if let Some(tool_calls) = tool_calls.clone() {
                message.push(("tool_calls", tool_calls));
            }
            if let Some(reasoning_details) = reasoning_details.clone() {
                message.push(("reasoning_details", reasoning_details));
            }
            let mut fields = vec![
                ("id", Json::string(id)),
                ("object", Json::string("chat.completion")),
                ("created", Json::number(unix_seconds())),
                ("model", Json::string(&response_model)),
                (
                    "choices",
                    Json::Array(vec![object([
                        ("index", Json::number(0)),
                        ("message", object(message)),
                        ("finish_reason", Json::string(finish_reason)),
                    ])]),
                ),
            ];
            if let Some(usage) = usage {
                fields.push(("usage", usage));
            }
            HttpResponse::json(200, object(fields))
        }
        ClientShape::OpenAiCompletion => HttpResponse::json(
            200,
            object([
                ("id", Json::string(id)),
                ("object", Json::string("text_completion")),
                ("created", Json::number(unix_seconds())),
                ("model", Json::string(&response_model)),
                (
                    "choices",
                    Json::Array(vec![object([
                        ("index", Json::number(0)),
                        ("text", Json::string(text)),
                        ("logprobs", Json::Null),
                        ("finish_reason", Json::string(finish_reason)),
                    ])]),
                ),
            ]),
        ),
        ClientShape::OpenAiResponses => HttpResponse::json(
            200,
            responses_from_parts(
                &id,
                &response_model,
                &text,
                refusal,
                tool_calls.as_ref(),
                reasoning_details.as_ref(),
                usage.as_ref(),
                finish_reason,
            ),
        ),
        ClientShape::Anthropic => {
            let text = anthropic_text_with_refusal(&text, refusal);
            let message = anthropic_openai::anthropic_message(
                &id,
                &response_model,
                &text,
                tool_calls.as_ref(),
                usage.as_ref(),
                finish_reason,
            );
            let status = if message.get("type").and_then(Json::as_str) == Some("error") {
                if finish_reason == "content_filter" {
                    400
                } else {
                    502
                }
            } else {
                200
            };
            HttpResponse::json(status, message)
        }
        ClientShape::Embeddings
        | ClientShape::AudioSpeech
        | ClientShape::AudioTranscription
        | ClientShape::ImageEdit
        | ClientShape::ImageGeneration
        | ClientShape::VideoGeneration
        | ClientShape::MediaTask => HttpResponse::error(502, "unsupported response normalization"),
        // Direct System One responses return verbatim above; reaching here means
        // the route needed a rewrite, which no System One provider performs.
        ClientShape::SystemOne => HttpResponse::error(502, "unsupported response normalization"),
    }
}

pub(crate) fn append_to_direct_body(body: &[u8], command: &str) -> Option<Json> {
    let mut value = Json::parse(body).ok()?;
    let suffix = format!("\n\n{command}");
    let mut patched = false;
    if let Some(Json::Array(choices)) = value.get_mut("choices") {
        if let Some(choice) = choices.first_mut() {
            if let Some(message) = choice.get_mut("message") {
                if let Some(Json::String(content)) = message.get_mut("content") {
                    content.push_str(&suffix);
                    patched = true;
                }
            }
            if !patched {
                if let Some(Json::String(text)) = choice.get_mut("text") {
                    text.push_str(&suffix);
                    patched = true;
                }
            }
        }
    }
    if patched { Some(value) } else { None }
}

#[cfg(test)]
mod tests;
