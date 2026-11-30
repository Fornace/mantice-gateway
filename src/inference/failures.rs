//! Transport failure settlement and route-health evidence boundaries.

use super::*;
use crate::{live_events::trace::Trace, route_failure_events::CircuitTrigger};
use std::time::Instant;

/// Trusted transient HTTP statuses remain retryable even with an HTML edge body.
pub(super) fn retryable_http_rejection(response: &CurlResponse) -> bool {
    matches!(response.status, 408 | 429 | 500..=599)
        || (retryable_upstream_status(response.status)
            && !unreadable_error_envelope(&response.body))
}

/// A byte-size refusal needs the same recognizable contract as a local cap.
/// Do not invent an upstream byte limit or reinterpret explicit policy evidence.
pub(super) fn upstream_rejection_response(response: CurlResponse) -> HttpResponse {
    if response.status == 413 && !is_content_moderation_refusal(&response.body) {
        let mut rejection = upstream_request_too_large_error(response.retry_after.as_deref());
        if let Some(delay) = response.retry_after {
            rejection.headers.push(("Retry-After".into(), delay));
        }
        return rejection;
    }
    HttpResponse {
        status: response.status,
        content_type: response.content_type,
        headers: Vec::new(),
        body: response.body,
    }
}

pub(super) fn record_http_failure(
    candidate: &Candidate,
    model: &str,
    attempt: u64,
    latency: u64,
    response: &CurlResponse,
    trace: &Trace<'_>,
) -> &'static str {
    let status = response.status;
    let health =
        if request_scoped_upstream_deadline(status, &String::from_utf8_lossy(&response.body)) {
            RequestHealthOutcome::Neutral
        } else if status == 404 || route_shape_rejection(status) {
            RequestHealthOutcome::CapabilityMiss
        } else {
            RequestHealthOutcome::Failure
        };
    finish_provider_request(&candidate.provider, health, latency);
    finish_deployment_request(&candidate.deployment, health, latency);
    let reason = live_events::status_reason(status);
    trace.rejected(candidate, model, attempt, reason, latency, response);
    reason
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SemanticMiss {
    ContentPolicy,
    Context,
    /// The route cannot take this request's content parts, typically an image
    /// sent to a text-only model. Tallied like the others: once every attempted
    /// route has declined the content, the client needs a rejection it can
    /// classify. A provider's own dialect for this is not one: z.ai answers
    /// code 1210, "messages.content.type is invalid, allowed values: text",
    /// which no client keys on, so an agent turn carrying a screenshot simply
    /// died. The upstream text is preserved as evidence inside the composed
    /// rejection instead.
    Modality,
}

fn miss_reason(miss: SemanticMiss) -> &'static str {
    match miss {
        SemanticMiss::ContentPolicy => "content_policy_violation",
        SemanticMiss::Context => "context_length_exceeded",
        SemanticMiss::Modality => "modality_not_supported",
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record_semantic_miss(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    upstream_model: &str,
    attempt: u64,
    latency: u64,
    response: &CurlResponse,
    trace: &Trace<'_>,
) -> Option<SemanticMiss> {
    let body = &response.body;
    let (miss, reason) = if is_content_moderation_refusal(body) {
        (SemanticMiss::ContentPolicy, "content_policy_violation")
    } else if is_context_length_exceeded(body) {
        (SemanticMiss::Context, "context_length_exceeded")
    } else if is_modality_unsupported(body) {
        (SemanticMiss::Modality, "modality_not_supported")
    } else {
        let miss = error_classifier::classify(state, candidate, upstream_model, body, trace)?;
        (miss, miss_reason(miss))
    };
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
        upstream_model,
        attempt,
        reason,
        latency,
        response,
    );
    Some(miss)
}

/// Once content has been committed to the client, switching upstreams would corrupt the
/// answer it is already reading. End the response with a visible `network_error` terminal
/// and keep the late failure neutral to shared route health. A stream that only ever sent
/// keep-alive comments is not committed and never reaches here: it fails over instead.
#[allow(clippy::too_many_arguments)]
pub(super) fn streaming_transport_failure(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    config_id: &str,
    requested_model: &str,
    model: &str,
    attempt: u64,
    token_hash: Option<String>,
    input_tokens: u64,
    latency: u64,
    started: Instant,
    trace: &Trace<'_>,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
    client_shape: ClientShape,
    code: i32,
    message: &str,
    phase: upstream_http::TransportPhase,
    route_generation: u64,
) -> HttpResponse {
    let _ = transport_failure(
        state,
        candidate,
        route_key,
        model,
        requested_model,
        attempt,
        token_hash.as_deref(),
        latency,
        trace,
        code,
        message,
        phase,
        route_generation,
        false,
    );
    record_failure(
        state,
        config_id,
        requested_model,
        token_hash,
        502,
        started.elapsed(),
        input_tokens,
    );
    trace.finish_route(
        candidate,
        model,
        attempt,
        "stream_transport_failure",
        502,
        started.elapsed(),
    );
    stream_or_response(
        true,
        stream_sink,
        client_shape,
        model,
        "network_error",
        "upstream stream interrupted",
        HttpResponse::error(502, "upstream stream interrupted"),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn transport_failure(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    upstream_model: &str,
    requested_model: &str,
    attempt: u64,
    token_hash: Option<&str>,
    latency: u64,
    trace: &Trace<'_>,
    code: i32,
    message: &str,
    phase: upstream_http::TransportPhase,
    route_generation: u64,
    open_circuit: bool,
) -> String {
    let health = if open_circuit {
        RequestHealthOutcome::Failure
    } else {
        RequestHealthOutcome::Neutral
    };
    finish_provider_request(&candidate.provider, health, latency);
    finish_deployment_request(&candidate.deployment, health, latency);
    let reason = live_events::transport_reason(code, phase);
    trace.transport_failed(candidate, upstream_model, attempt, latency, code, phase);
    let last_error = format!("curl {code}: {message}");
    trace.note(candidate, upstream_model, "attempted", 0, &last_error);
    if open_circuit {
        open_route_circuit(
            state,
            route_key,
            route_generation,
            0,
            &last_error,
            None,
            CircuitTrigger {
                token_hash,
                request_id: trace.request_id(),
                deployment_id: &candidate.deployment.config.id,
                requested_model,
                attempt,
                failover_depth: candidate.failover_depth,
                transport_code: code as i64,
                reason,
            },
        );
    } else {
        release_route_probe(state, route_key);
    }
    last_error
}

/// A quarantined route never reaches the upstream, so the plan must report the
/// failure that closed it -- otherwise the terminal error can only say the
/// route was skipped, not why.
pub(super) fn note_quarantined(
    state: &AppState,
    trace: &Trace<'_>,
    candidate: &Candidate,
    upstream_model: &str,
    route_key: &RouteKey,
) {
    let (status, reason) = route_circuit_failure(state, route_key).unwrap_or_default();
    trace.note(candidate, upstream_model, "quarantined", status, &reason);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_http_rejection(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    route_generation: u64,
    response: &CurlResponse,
    config: &ProviderConfig,
    token_hash: Option<&str>,
    requested_model: &str,
    attempt: u64,
    reason: &'static str,
    trace: &Trace<'_>,
) -> bool {
    plugin::active_plugin().on_rejection(config, &candidate.deployment.config, response);
    if response.status == 401 && config.auth_kind == crate::oauth_refresh::OAUTH_REFRESH_AUTH_KIND {
        match crate::oauth_refresh::force_refresh_provider_oauth(state, &config.id) {
            Ok(_) => {
                eprintln!(
                    "refreshed expired oauth token on HTTP 401 for {}",
                    config.id
                );
                release_route_probe(state, route_key);
                return true;
            }
            Err(err) => {
                eprintln!("oauth refresh failed after 401 for {}: {err}", config.id);
            }
        }
    }
    if shared_route_failure_status(response.status) {
        let failure_body = String::from_utf8_lossy(&response.body);
        open_route_circuit(
            state,
            route_key,
            route_generation,
            response.status,
            &failure_body,
            response.retry_after.as_deref(),
            CircuitTrigger {
                token_hash,
                request_id: trace.request_id(),
                deployment_id: &candidate.deployment.config.id,
                requested_model,
                attempt,
                failover_depth: candidate.failover_depth,
                transport_code: 0,
                reason,
            },
        );
    } else {
        release_route_probe(state, route_key);
    }
    false
}
