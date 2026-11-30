use crate::*;
mod error_envelope;
mod input_cache;
mod output_cache;
mod policy_codes;
pub(crate) use error_envelope::evidence as error_envelope_evidence;
pub(crate) use error_envelope::policy_body as policy_error_body;
pub(crate) use error_envelope::unreadable as unreadable_error_envelope;
pub(crate) use input_cache::{note_observed_input, observed_input_ceiling};
pub(crate) use output_cache::{remember_route_output_limit, route_output_limit};
pub(crate) use policy_codes::moderation_code_evidence;

pub(crate) fn configured_output_limit(params: &Json, model: &str) -> Option<u64> {
    let configured = params
        .get("capabilities")
        .or_else(|| params.get("generation_capabilities"))
        .and_then(|capabilities| {
            ["max_output_tokens", "max_completion_tokens", "max_tokens"]
                .iter()
                .find_map(|key| {
                    capabilities
                        .get(key)
                        .and_then(Json::as_u64)
                        .filter(|value| *value > 0)
                })
        });
    configured.or_else(|| card_limit(&effective_model_card(params, model), "max_output_tokens"))
}

pub(crate) fn requested_max_output_tokens(body: &Json) -> Option<u64> {
    ["max_output_tokens", "max_completion_tokens", "max_tokens"]
        .iter()
        .find_map(|key| {
            body.get(key)
                .and_then(Json::as_u64)
                .filter(|value| *value > 0)
        })
}

pub(crate) fn deployment_output_override(params: &Json) -> Option<u64> {
    ["max_output_tokens", "max_completion_tokens", "max_tokens"]
        .iter()
        .find_map(|key| {
            params
                .get(key)
                .and_then(Json::as_u64)
                .filter(|value| *value > 0)
        })
        .or_else(|| {
            params.get("defaults").and_then(|defaults| {
                ["max_output_tokens", "max_completion_tokens", "max_tokens"]
                    .iter()
                    .find_map(|key| {
                        defaults
                            .get(key)
                            .and_then(Json::as_u64)
                            .filter(|value| *value > 0)
                    })
            })
        })
}

pub(crate) fn clamp_output_tokens(body: &mut Json, limit: u64) {
    let Json::Object(values) = body else {
        return;
    };
    for key in ["max_output_tokens", "max_completion_tokens", "max_tokens"] {
        if let Some(value) = values.get_mut(key)
            && value.as_u64().is_some_and(|requested| requested > limit)
        {
            *value = Json::number(limit);
        }
    }
}

pub(crate) fn capability_limit_from_error(body: &[u8]) -> Option<u64> {
    let bounded = upstream_http::error_body_prefix(body);
    let text = Json::parse(bounded.as_bytes())
        .ok()
        .and_then(|value| capability_error_text(&value))
        .unwrap_or(bounded);
    let lower = text.to_ascii_lowercase();
    if !lower.contains("max_tokens") && !lower.contains("max output") {
        return None;
    }
    if let Some(start) = text.find('[')
        && let Some(end_offset) = text[start + 1..].find(']')
    {
        let end = start + 1 + end_offset;
        let mut values = text[start + 1..end].split(',').map(str::trim);
        let _minimum = values.next()?.parse::<u64>().ok()?;
        let maximum = values.next()?.parse::<u64>().ok()?;
        if maximum > 0 {
            return Some(maximum);
        }
    }
    let lower_start = lower
        .find("max_tokens")
        .or_else(|| lower.find("max output"))?;
    let slice = &text[lower_start..];
    let nums: Vec<u64> = slice
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse::<u64>().ok())
        .filter(|&n| n > 0 && n <= 1_000_000)
        .collect();
    if nums.len() >= 2 {
        nums.into_iter().max()
    } else if nums.len() == 1 {
        Some(nums[0])
    } else {
        None
    }
}

pub(crate) fn capability_error_text(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => {
            let lower = text.to_ascii_lowercase();
            (lower.contains("max_tokens") || lower.contains("max output")).then_some(text.clone())
        }
        Json::Object(values) => values.values().find_map(capability_error_text),
        Json::Array(values) => values.iter().find_map(capability_error_text),
        _ => None,
    }
}

pub(crate) fn queue_capability_repair(
    candidates: &mut Vec<Candidate>,
    index: usize,
    candidate: &Candidate,
    requested_max: Option<u64>,
    limit: u64,
) {
    // One initial attempt plus two repairs per destination per request. A
    // provider can keep lowering its claimed limit; that must not indefinitely
    // postpone the next eligible destination or grow this queue without bound.
    let attempts = candidates[..index]
        .iter()
        .filter(|previous| previous.deployment.config.id == candidate.deployment.config.id)
        .count();
    if attempts >= 3 {
        return;
    }
    let needs_repair = match candidate.capability_limit {
        Some(existing) => limit < existing,
        None => requested_max.is_none_or(|requested| requested > limit),
    };
    if !needs_repair {
        return;
    }
    let mut repaired = candidate.clone();
    repaired.capability_limit = Some(limit);
    let insert_at = candidates[index..]
        .iter()
        .position(|next| next.group != candidate.group)
        .map(|offset| index + offset)
        .unwrap_or(candidates.len());
    candidates.insert(insert_at, repaired);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_capability_mismatch(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    model: &str,
    attempt: u64,
    latency: u64,
    response: &CurlResponse,
    trace: &live_events::trace::Trace<'_>,
) -> Option<u64> {
    let limit = capability_limit_from_error(&response.body)?;
    remember_route_output_limit(state, route_key, limit);
    finish_provider_request(
        &candidate.provider,
        RequestHealthOutcome::CapabilityMiss,
        latency,
    );
    finish_deployment_request(
        &candidate.deployment,
        RequestHealthOutcome::CapabilityMiss,
        latency,
    );
    release_route_probe(state, route_key);
    trace.rejected(
        candidate,
        model,
        attempt,
        "capability_mismatch",
        latency,
        response,
    );
    Some(limit)
}

pub(crate) fn error_text_from_body(body: &[u8]) -> String {
    error_envelope::text(body)
}

pub(crate) fn error_code_from_body(body: &[u8]) -> Option<String> {
    let value = error_envelope::parse(body)?;
    let code = error_envelope::code(&value)?;
    code.as_str()
        .map(str::to_owned)
        .or_else(|| code.as_u64().map(|code| code.to_string()))
}

pub fn find_string_in_json(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => Some(text.clone()),
        Json::Object(values) => {
            if let Some(msg) = values.get("message").and_then(Json::as_str) {
                return Some(msg.to_string());
            }
            if let Some(msg) = values.get("error").and_then(Json::as_str) {
                return Some(msg.to_string());
            }
            values.values().find_map(find_string_in_json)
        }
        Json::Array(values) => values.iter().find_map(find_string_in_json),
        _ => None,
    }
}

pub(crate) fn is_content_moderation_refusal(body: &[u8]) -> bool {
    if moderation_code_evidence(body).recognized_code().is_some() {
        return true;
    }
    let text = error_text_from_body(body);
    let lower = text.to_ascii_lowercase();

    lower.contains("inappropriate content")
        || lower.contains("inappropriate_content")
        || lower.contains("datainspectionfailed")
        || lower.contains("data_inspection_failed")
        || lower.contains("content_filter")
        || lower.contains("content filter")
        || lower.contains("content_policy_violation")
        || lower.contains("content management policy")
        || lower.contains("content moderation")
        || lower.contains("content_moderation")
        || lower.contains("output_blocked")
        || lower.contains("output blocked")
        || lower.contains("safety policy")
        || lower.contains("safety_policy")
        || lower.contains("triggered safety")
}

/// A route that cannot accept this request's content parts — an image sent to a
/// text-only model, in practice.
///
/// This is not a malformed request even though the upstream answers 400: another
/// route in the same group may accept it happily, so it has to drive failover
/// rather than be handed back to the client. Without this classification a
/// screenshot dies on whichever text-only route happens to sit at priority 0,
/// while every vision-capable route below it goes untried.
pub(crate) fn is_modality_unsupported(body: &[u8]) -> bool {
    // z.ai's code for a non-text content part, the same way 1261 is its code for
    // context overflow: "messages.content.type is invalid, allowed values:
    // ['text']".
    if error_code_from_body(body).as_deref() == Some("1210") {
        return true;
    }
    let text = error_text_from_body(body);
    let lower = text.to_ascii_lowercase();

    lower.contains("modality_not_supported")
        || lower.contains("content.type is invalid")
        || lower.contains("does not support image")
        || lower.contains("image input")
        || lower.contains("invalid content type")
        || lower.contains("unsupported content type")
}

pub(crate) fn is_context_length_exceeded(body: &[u8]) -> bool {
    if matches!(
        error_code_from_body(body).as_deref(),
        Some("1261" | "context_length_exceeded" | "context_window_exceeded")
    ) {
        return true;
    }
    let text = error_text_from_body(body);
    let lower = text.to_ascii_lowercase();

    lower.contains("input length")
        || lower.contains("context length")
        || lower.contains("context_length_exceeded")
        || lower.contains("context_window_exceeded")
        || lower.contains("your input exceeds the context window of this model")
        || lower.contains("maximum context length")
        || lower.contains("prompt is too long")
        || lower.contains("prompt length")
}
