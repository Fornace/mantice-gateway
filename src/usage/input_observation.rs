use super::normalize::{usage_object, visit_responses};
use crate::*;

/// Separate explicit input observations from billing fallbacks. Byte estimates
/// are only a heuristic for supported text JSON, never multimedia token counts.
pub(crate) fn note_response_input(
    key: &RouteKey,
    prepared: &PreparedRequest,
    response: &CurlResponse,
) {
    if !matches!(prepared.provider_shape.as_str(), "openai" | "anthropic") {
        return;
    }
    let Ok(body) = Json::parse(&prepared.body) else {
        return;
    };
    if body.get("assets").is_some() || provider_adapters::request_has_non_text_parts(&body) {
        return;
    }
    let mut reported = None;
    visit_responses(&response.body, &response.content_type, |value| {
        if let Some(current) = reported_input(value) {
            reported = Some(reported.map_or(current, |previous: u64| previous.max(current)));
        }
    });
    let sent = estimate_tokens(&prepared.body);
    if let Some(reported) = reported {
        note_observed_input(key, sent, reported);
    }
}

fn reported_input(value: &Json) -> Option<u64> {
    let usage = usage_object(value)?;
    // Chat prompt_tokens is already total input. Responses input_tokens is also
    // total; its cached subset lives in input_tokens_details, not these fields.
    if let Some(prompt) = usage.get("prompt_tokens") {
        return prompt.as_u64();
    }
    let mut input = usage.get("input_tokens")?.as_u64()?;
    // Anthropic reports uncached, cache-read and cache-created input separately.
    // Invalid fields or overflow are not evidence for a smaller input ceiling.
    for field in ["cache_read_input_tokens", "cache_creation_input_tokens"] {
        if let Some(cached) = usage.get(field) {
            input = input.checked_add(cached.as_u64()?)?;
        }
    }
    Some(input)
}
