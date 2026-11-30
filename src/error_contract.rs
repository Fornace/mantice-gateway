//! The client-facing error contract: gateway-origin failures phrased so
//! agent CLIs (pi, codex, claude-code, and their forks) classify them
//! correctly. See docs/client-error-contract.md for the verified client
//! behavior this encodes and the adversarial reasoning behind each choice.
//!
//! Invariants:
//! - Size failures (400 token limit, 413 byte limit) carry phrasings that
//!   match the clients' context-overflow pattern tables, so they compact
//!   and retry instead of surfacing a dead turn.
//! - Availability failures (503) never contain overflow vocabulary, so
//!   clients wait rather than compact.
//! - Every body carries a stable machine `code`.

use crate::*;
pub(crate) mod deployment;
mod intake;
mod modality;
mod policy;
mod upstream;
pub(crate) use intake::{ConnectionRejection, request_timeout_error};
pub(crate) use modality::{
    modality_labels, unsupported_modality_error, unsupported_modality_message,
};
pub(crate) use policy::{content_policy_violation_error, content_policy_violation_message};
pub(crate) use upstream::{AttemptOutcome, upstream_failed_error};

/// Three detector-anchored sentences: the Anthropic phrasing (pi,
/// claude-code), the OpenAI phrasing, and the OpenRouter phrasing. Each
/// matches a different family of client pattern tables.
pub(crate) fn size_exceeded_message(input_tokens: u64, max_tokens: u64) -> String {
    if input_tokens > max_tokens {
        format!(
            "prompt is too long: {input_tokens} tokens > {max_tokens} maximum. \
Your input exceeds the context window of this model. \
This endpoint's maximum context length is {max_tokens} tokens. \
However, you requested about {input_tokens} tokens."
        )
    } else {
        // Every route rejected a request that fits the advertised ceiling: the
        // route cards are lying about their real limit. Keep the detector
        // anchors but do not print arithmetic that contradicts itself.
        format!(
            "prompt is too long: every available route rejected this request as too large. \
Your input exceeds the context window of this model. \
This endpoint's maximum context length is {max_tokens} tokens."
        )
    }
}

/// Fallback when no route advertises an input limit but every attempt
/// still context-missed: keep the strongest anchor, skip fake numbers.
pub(crate) fn size_exceeded_message_without_limit(input_tokens: u64) -> String {
    format!(
        "prompt is too long: {input_tokens} estimated tokens exceeds the \
context window of every available route"
    )
}

fn contract_error(
    status: u16,
    message: impl Into<String>,
    error_type: &str,
    code: &str,
    details: Option<Json>,
) -> HttpResponse {
    let mut fields = vec![
        ("message", Json::string(message.into())),
        ("type", Json::string(error_type)),
        ("code", Json::string(code)),
    ];
    if let Some(details) = details {
        fields.push(("details", details));
    }
    let error = object(fields);
    HttpResponse::json(
        status,
        object([("type", Json::string("error")), ("error", error)]),
    )
}

/// 400: input exceeds every route's advertised context limit. `code` is
/// the exact string codex's classifier and pi's generic overflow pattern
/// both key on. `upstream_evidence` carries the bounded last provider error
/// when this rejection came from real upstream context misses.
pub(crate) fn context_length_exceeded_error(
    input_tokens: u64,
    max_tokens: Option<u64>,
    upstream_evidence: Option<&str>,
) -> HttpResponse {
    let message = match max_tokens {
        Some(max) => size_exceeded_message(input_tokens, max),
        None => size_exceeded_message_without_limit(input_tokens),
    };
    let mut details = vec![("input_tokens", Json::number(input_tokens))];
    if let Some(max) = max_tokens {
        details.push(("max_input_tokens", Json::number(max)));
    }
    if let Some(evidence) = upstream_evidence {
        let bounded: String = evidence.chars().take(240).collect();
        if !bounded.is_empty() {
            details.push(("last_upstream_error", Json::string(bounded)));
        }
    }
    contract_error(
        400,
        message,
        "invalid_request_error",
        "context_length_exceeded",
        Some(object(details)),
    )
}

pub(crate) fn upstream_request_too_large_error(retry_after: Option<&str>) -> HttpResponse {
    contract_error(
        413,
        "request_too_large: upstream request body exceeds its accepted size; compact the conversation or reduce the request body".to_string(),
        "request_too_large",
        "request_too_large",
        retry_after.map(|delay| object([("retry_after", Json::string(delay))])),
    )
}

/// 503: the model group exists but every route is temporarily unavailable.
/// Deliberately free of overflow vocabulary so clients wait, not compact.
pub(crate) fn no_route_available_error(
    requested_model: &str,
    facts: &RoutePlanFacts,
) -> HttpResponse {
    let quota_only = facts.unavailable_routes > 0
        && facts.failure_classes.quota_exhausted == facts.unavailable_routes;
    let reason = if quota_only {
        "all compatible routes have quota exceeded"
    } else {
        "all routes are temporarily unavailable"
    };
    let message = match facts.retry_after_seconds {
        Some(seconds) => format!(
            "no healthy provider for {requested_model}: {reason}, earliest recovery in {seconds} seconds"
        ),
        None => format!("no healthy provider for {requested_model}: {reason}"),
    };
    let mut details = vec![
        ("compatible_routes", Json::number(facts.compatible_routes)),
        ("unavailable_routes", Json::number(facts.unavailable_routes)),
        // Kept as an alias for clients consuming the first version of this contract.
        ("quarantined_routes", Json::number(facts.unavailable_routes)),
        (
            "failure_classes",
            object([
                (
                    "quota_exhausted",
                    Json::number(facts.failure_classes.quota_exhausted),
                ),
                (
                    "rate_limited",
                    Json::number(facts.failure_classes.rate_limited),
                ),
                (
                    "entitlement",
                    Json::number(facts.failure_classes.entitlement),
                ),
                ("transport", Json::number(facts.failure_classes.transport)),
                (
                    "upstream_5xx",
                    Json::number(facts.failure_classes.upstream_5xx),
                ),
                (
                    "upstream_other",
                    Json::number(facts.failure_classes.upstream_other),
                ),
            ]),
        ),
    ];
    if let Some(seconds) = facts.retry_after_seconds {
        details.push(("retry_after_seconds", Json::number(seconds)));
    }
    if let Some(seconds) = facts.probe_after_seconds {
        details.push(("probe_after_seconds", Json::number(seconds)));
    }
    if let Some(timestamp) = facts.quota_reset_at {
        details.push(("quota_reset_at", Json::number(timestamp)));
    }
    let mut response = contract_error(
        503,
        message,
        "gateway_error",
        "no_route_available",
        Some(object(details)),
    );
    if let Some(seconds) = facts.retry_after_seconds {
        response
            .headers
            .push(("Retry-After".to_string(), seconds.to_string()));
    }
    response
}

/// 400: the model exists, but no configured route can satisfy this request's
/// protocol and feature requirements. This is a contract mismatch, not an
/// availability failure, so clients must not retry it as a transient 503.
pub(crate) fn no_compatible_route_error(
    requested_model: &str,
    configured_routes: u64,
    incompatible_routes: u64,
    mismatches: RequirementMismatches,
) -> HttpResponse {
    let mut mismatch_fields = Vec::new();
    for (name, count) in [
        ("api_shape", mismatches.shape),
        ("buffered_response", mismatches.buffered),
        ("streaming", mismatches.streaming),
        ("tools", mismatches.tools),
        ("non_text_content", mismatches.content),
    ] {
        if count > 0 {
            mismatch_fields.push((name, Json::number(count)));
        }
    }
    contract_error(
        400,
        format!("no route for {requested_model} satisfies this request's required capabilities"),
        "invalid_request_error",
        "no_compatible_route",
        Some(object([
            ("configured_routes", Json::number(configured_routes)),
            ("incompatible_routes", Json::number(incompatible_routes)),
            ("requirement_mismatches", object(mismatch_fields)),
        ])),
    )
}

/// 500: the group exists, but its route plan cannot be evaluated because
/// configured routes reference provider state that is absent at runtime.
pub(crate) fn route_configuration_error(
    requested_model: &str,
    configured_routes: u64,
    configuration_error_routes: u64,
) -> HttpResponse {
    contract_error(
        500,
        format!("routing configuration for {requested_model} is incomplete"),
        "gateway_error",
        "route_configuration_error",
        Some(object([
            ("configured_routes", Json::number(configured_routes)),
            (
                "configuration_error_routes",
                Json::number(configuration_error_routes),
            ),
        ])),
    )
}

/// 404: the requested model maps to no group in the registry. Clients must
/// fail fast (a typo retried forever is the current behavior this fixes).
pub(crate) fn model_not_found_error(requested_model: &str) -> HttpResponse {
    contract_error(
        404,
        format!("model {requested_model} does not exist on this gateway"),
        "invalid_request_error",
        "model_not_found",
        Some(object([("model", Json::string(requested_model))])),
    )
}

/// 404: unknown request path.
pub(crate) fn unknown_route_error() -> HttpResponse {
    contract_error(
        404,
        "route not found",
        "gateway_error",
        "unknown_route",
        None,
    )
}

/// OpenAI Responses clients (including codex) classify a context overflow
/// from the `error.code` inside an SSE `response.failed` event, not from an
/// HTTP error body. Translate only deterministic request errors. Availability
/// remains a real 503 so transport retry and `Retry-After` keep working.
pub(crate) fn adapt_error_for_client(
    shape: ClientShape,
    wants_event_stream: bool,
    response: HttpResponse,
) -> HttpResponse {
    if shape != ClientShape::OpenAiResponses || !wants_event_stream {
        return response;
    }
    let Ok(body) = Json::parse(&response.body) else {
        return response;
    };
    let Some(error) = body.get("error") else {
        return response;
    };
    let Some(code) = error.get("code").and_then(Json::as_str) else {
        return response;
    };
    let event_code = match code {
        "context_length_exceeded" => "context_length_exceeded",
        // Codex maps invalid_prompt to a non-retryable InvalidRequest.
        "model_not_found" | "no_compatible_route" | "content_policy_violation" => "invalid_prompt",
        // Byte compaction is the same recovery action. Preserve the exact
        // gateway condition in `mantice_code` below.
        "request_too_large"
            if error
                .get("details")
                .and_then(|d| d.get("retry_after"))
                .is_some() =>
        {
            "rate_limit_exceeded"
        }
        "request_too_large" => "context_length_exceeded",
        _ => return response,
    };
    let message = error
        .get("message")
        .and_then(Json::as_str)
        .unwrap_or("request failed");
    responses_failed_event(event_code, code, message, error.get("details").cloned())
}

pub(crate) fn request_wants_event_stream(request: &HttpRequest) -> bool {
    request
        .headers
        .get("accept")
        .is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"))
        || Json::parse(&request.body)
            .ok()
            .and_then(|body| body.get("stream").and_then(Json::as_bool))
            == Some(true)
}

pub fn responses_failed_event_body(
    event_code: &str,
    mantice_code: &str,
    message: &str,
    details: Option<Json>,
) -> Vec<u8> {
    let mut error = vec![
        ("code", Json::string(event_code)),
        ("message", Json::string(message)),
        ("mantice_code", Json::string(mantice_code)),
    ];
    if let Some(details) = details {
        error.push(("details", details));
    }
    let event = object([
        ("type", Json::string("response.failed")),
        ("sequence_number", Json::number(1)),
        (
            "response",
            object([
                ("id", Json::string("resp_mantice_error")),
                ("object", Json::string("response")),
                ("created_at", Json::number(unix_seconds())),
                ("status", Json::string("failed")),
                ("error", object(error)),
                ("usage", Json::Null),
            ]),
        ),
    ]);
    format!("event: response.failed\ndata: {}\n\n", event.encode()).into_bytes()
}

pub(crate) fn responses_failed_event(
    event_code: &str,
    mantice_code: &str,
    message: &str,
    details: Option<Json>,
) -> HttpResponse {
    HttpResponse::text(
        200,
        "text/event-stream; charset=utf-8",
        responses_failed_event_body(event_code, mantice_code, message, details),
    )
}
