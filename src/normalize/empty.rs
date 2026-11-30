use crate::*;

/// True when a buffered upstream 2xx carries content or an intentional refusal.
///
/// Buffered direct chat/Responses and normalized responses are inspected. Other protocols,
/// the legacy completion adapter, and unparseable bodies are left alone. The caller must
/// exclude committed streams, whose captured body is not a buffered response.
/// An empty result means the provider returned
/// `finish_reason: stop` with no text and no tool_calls which stalls agentic clients (they record an empty turn and give up).
pub(crate) fn response_has_usable_content(
    shape: ClientShape,
    prepared: &PreparedRequest,
    response: &CurlResponse,
) -> bool {
    if let Some(usable) = plugin::active_plugin().usable_content(prepared, &response.body) {
        return usable;
    }
    // Empty-completion failover protects conversational turns. Media, audio,
    // embedding and task responses have their own envelopes and normalizers;
    // interpreting those as chat text rejects valid payloads before they can
    // reach format-specific normalization.
    if !matches!(
        shape,
        ClientShape::OpenAiChat
            | ClientShape::OpenAiCompletion
            | ClientShape::OpenAiResponses
            | ClientShape::Anthropic
    ) {
        // A System One body is a typed answer set, not a completion envelope:
        // it is usable only when it answers exactly the questions asked.
        if shape == ClientShape::SystemOne {
            return crate::systemone::response_is_complete(prepared, response);
        }
        return true;
    }
    if prepared.direct && !matches!(shape, ClientShape::Anthropic) {
        if shape == ClientShape::OpenAiChat {
            return direct_chat_has_usable_content(prepared, response);
        }
        if shape == ClientShape::OpenAiResponses {
            return direct_responses_has_usable_content(prepared, response);
        }
        return true;
    }
    if prepared.legacy_completion_chat_adapter {
        return true;
    }
    let Ok(parsed) = Json::parse(&response.body) else {
        return true;
    };
    if response_content::has_generated_output(&parsed)
        || (buffered_length_terminal(&parsed) && response_content::length_is_measured(&parsed))
    {
        return true;
    }
    if !extract_response_text(&prepared.provider_shape, &parsed)
        .trim()
        .is_empty()
    {
        return true;
    }
    parsed
        .get("choices")
        .and_then(Json::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("tool_calls"))
        .and_then(Json::as_array)
        .is_some_and(|calls| !calls.is_empty())
}

fn direct_responses_has_usable_content(
    prepared: &PreparedRequest,
    response: &CurlResponse,
) -> bool {
    let Ok(mut parsed) = Json::parse(&response.body) else {
        return true;
    };
    let adapter = prepared
        .adapter
        .clone()
        .unwrap_or_else(provider_adapters::standard);
    let api = provider_adapters::upstream_api(prepared, ClientShape::OpenAiResponses);
    provider_adapters::adapt_response(&mut parsed, &adapter, &api);
    if parsed.get("object").and_then(Json::as_str) != Some("response") {
        return true;
    }
    if parsed.get("status").and_then(Json::as_str) == Some("incomplete")
        && parsed
            .get("incomplete_details")
            .and_then(|details| details.get("reason"))
            .and_then(Json::as_str)
            == Some("max_output_tokens")
    {
        return response_content::length_is_measured(&parsed);
    }
    // Pending work, cancellation and other incomplete terminals must not replay.
    if parsed.get("status").and_then(Json::as_str) != Some("completed") {
        return true;
    }
    if parsed
        .get("output_text")
        .and_then(Json::as_str)
        .is_some_and(|text| !text.trim().is_empty())
    {
        return true;
    }
    let Some(items) = parsed.get("output").and_then(Json::as_array) else {
        // Unknown envelopes need protocol validation, not empty-answer guessing.
        return true;
    };
    items.iter().any(|item| {
        if item.get("type").and_then(Json::as_str) != Some("message") {
            // Tools, programs and future output item kinds are not empty text.
            return true;
        }
        let Some(parts) = item.get("content").and_then(Json::as_array) else {
            return true;
        };
        parts.iter().any(|part| {
            if part.get("type").and_then(Json::as_str) != Some("output_text") {
                // In particular, refusals are intentional and never fail over.
                return true;
            }
            part.get("text")
                .and_then(Json::as_str)
                .is_none_or(|text| !text.trim().is_empty())
        })
    })
}

fn direct_chat_has_usable_content(prepared: &PreparedRequest, response: &CurlResponse) -> bool {
    let Ok(mut parsed) = Json::parse(&response.body) else {
        // Invalid JSON is a protocol defect, not evidence of an empty completion.
        return true;
    };
    let adapter = prepared
        .adapter
        .clone()
        .unwrap_or_else(provider_adapters::standard);
    let api = provider_adapters::upstream_api(prepared, ClientShape::OpenAiChat);
    provider_adapters::adapt_response(&mut parsed, &adapter, &api);
    let Some(choices) = parsed.get("choices").and_then(Json::as_array) else {
        // Do not reinterpret an unknown envelope (including a provider error) here.
        return true;
    };
    if response_content::has_generated_output(&parsed)
        || (buffered_length_terminal(&parsed) && response_content::length_is_measured(&parsed))
    {
        return true;
    }
    choices.iter().any(|choice| {
        if matches!(
            choice.get("finish_reason").and_then(Json::as_str),
            Some("content_filter")
        ) {
            return true;
        }
        let Some(message) = choice.get("message") else {
            return true;
        };
        // A refusal is an intentional terminal, never availability failover.
        if message
            .get("refusal")
            .is_some_and(|value| value != &Json::Null)
        {
            return true;
        }
        if message.get("content").is_some_and(|value| match value {
            Json::Null => false,
            Json::String(text) => !text.trim().is_empty(),
            Json::Array(parts) => !parts.is_empty(),
            _ => true,
        }) {
            return true;
        }
        message
            .get("tool_calls")
            .and_then(Json::as_array)
            .is_some_and(|calls| !calls.is_empty())
            || ["function_call", "audio"]
                .iter()
                .any(|field| message.get(field).is_some_and(|value| value != &Json::Null))
    })
}

fn buffered_length_terminal(value: &Json) -> bool {
    value
        .get("candidates")
        .and_then(Json::as_array)
        .is_some_and(|candidates| {
            candidates.iter().any(|candidate| {
                candidate.get("finishReason").and_then(Json::as_str) == Some("MAX_TOKENS")
            })
        })
        || value.get("stop_reason").and_then(Json::as_str) == Some("max_tokens")
        || value
            .get("choices")
            .and_then(Json::as_array)
            .is_some_and(|choices| {
                choices.iter().any(|choice| {
                    choice.get("finish_reason").and_then(Json::as_str) == Some("length")
                })
            })
}

/// Empty-completion failure: when a buffered 2xx has no usable content,
/// record the soft-failover bookkeeping (neutral health so the route is not punished,
/// released probe, trace event) and return true so the attempt loop moves on. A stream that
/// committed nothing (`stream_without_content`) is the same condition observed live: the
/// client received no bytes yet, so failing over is still safe. The final empty
/// candidate also fails: exhaustion must never record an empty turn as success.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fail_over_empty_completion(
    state: &AppState,
    shape: ClientShape,
    prepared: &PreparedRequest,
    response: &CurlResponse,
    candidate: &Candidate,
    route_key: &RouteKey,
    model: &str,
    attempt: u64,
    latency: u64,
    _more_candidates: bool,
    stream_without_content: bool,
    trace: &crate::live_events::trace::Trace,
) -> bool {
    // Hosted tools may have performed work even when no assistant output arrives.
    // An accepted operation must not be submitted again through empty recovery.
    if response_content::has_server_tools(&prepared.body) {
        return false;
    }
    if !stream_without_content && response_has_usable_content(shape, prepared, response) {
        return false;
    }
    finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
    finish_deployment_request(
        &candidate.deployment,
        RequestHealthOutcome::Neutral,
        latency,
    );
    release_route_probe(state, route_key);
    // A System One body that answers the wrong questions is an upstream protocol
    // defect, not an empty chat turn; name it that way in the trace.
    let reason = if shape == ClientShape::SystemOne && !stream_without_content {
        "systemone_answer_defect"
    } else {
        "empty_completion"
    };
    trace.attempt_finished(candidate, model, attempt, reason, response.status, latency);
    true
}

#[cfg(test)]
mod tests;
