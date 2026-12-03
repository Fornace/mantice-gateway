//! A response that exceeds gateway capacity is terminal, not a retryable route miss.
use super::*;

// Only the upstream transport can set this marker. Handle it
// before rejection repair/shape failover; provider JSON cannot opt into it.
pub(super) fn transport_terminal(
    s: &settlement::Settlement<'_>,
    response: CurlResponse,
) -> HttpResponse {
    finish_provider_request(
        &s.candidate.provider,
        RequestHealthOutcome::Neutral,
        s.latency,
    );
    finish_deployment_request(
        &s.candidate.deployment,
        RequestHealthOutcome::Neutral,
        s.latency,
    );
    release_route_probe(s.state, s.route_key);
    s.trace.rejected(
        s.candidate,
        s.model,
        s.attempt,
        "image_response_terminal",
        s.latency,
        &response,
    );
    s.trace.finish_route(
        s.candidate,
        s.model,
        s.attempt,
        "image_response_terminal",
        response.status,
        s.started.elapsed(),
    );
    let mut delivered = upstream_rejection_response(response);
    delivered
        .headers
        .push(("x-should-retry".into(), "false".into()));
    delivered
}

/// Post-submission failures on paid fal edit routes are terminal: the model
/// may already have run, so the request is never resubmitted automatically.
pub(super) fn is_fal_edit_terminal(config_kind: &str, model: &str) -> bool {
    config_kind == "fal"
        && matches!(
            model,
            IDEOGRAM_EDIT_MODEL | SEEDREAM_EDIT_MODEL | FLUX3_EDIT_MODEL
        )
}

pub(super) fn fal_edit_terminal(
    s: &settlement::Settlement<'_>,
    response: CurlResponse,
) -> HttpResponse {
    finish_provider_request(
        &s.candidate.provider,
        RequestHealthOutcome::Neutral,
        s.latency,
    );
    finish_deployment_request(
        &s.candidate.deployment,
        RequestHealthOutcome::Neutral,
        s.latency,
    );
    release_route_probe(s.state, s.route_key);
    s.trace.rejected(
        s.candidate,
        s.model,
        s.attempt,
        "image_upstream_http_rejected",
        s.latency,
        &response,
    );
    s.trace.finish_route(
        s.candidate,
        s.model,
        s.attempt,
        "image_upstream_http_rejected",
        422,
        s.started.elapsed(),
    );
    let message = if s.model == SEEDREAM_EDIT_MODEL {
        "Seedream submission failed; do not resubmit"
    } else if s.model == FLUX3_EDIT_MODEL {
        "FLUX 3 submission failed; do not resubmit"
    } else {
        "Ideogram submission failed; do not resubmit"
    };
    crate::normalize::image_delivery_terminal(
        "image_upstream_http_rejected",
        message,
        &response,
        &[],
    )
}

pub(super) struct CapacityInput<'a, 's> {
    pub(super) state: &'a AppState,
    pub(super) candidate: &'a Candidate,
    pub(super) route_key: &'a RouteKey,
    pub(super) config_id: &'a str,
    pub(super) requested_model: &'a str,
    pub(super) model: &'a str,
    pub(super) attempt: u64,
    pub(super) token_hash: Option<String>,
    pub(super) input_tokens: u64,
    pub(super) latency: u64,
    pub(super) started: Instant,
    pub(super) trace: &'a Trace<'a>,
    pub(super) stream_sink: &'a mut Option<ClientStreamSink<'s>>,
    pub(super) client_shape: ClientShape,
    pub(super) client_stream_started: bool,
    pub(super) error: upstream_http::Error,
}

pub(super) fn settle(input: CapacityInput<'_, '_>) -> HttpResponse {
    let kind = match input.error {
        upstream_http::Error::AllocationFailed => CapacityFailure::AllocationFailed,
        upstream_http::Error::HeadersTooLarge { .. } => CapacityFailure::HeadersTooLarge,
        _ => unreachable!("capacity handler only receives capacity errors"),
    };
    let response = capacity_failure(
        kind,
        input.state,
        input.candidate,
        input.route_key,
        input.config_id,
        input.requested_model,
        input.model,
        input.attempt,
        input.token_hash,
        input.input_tokens,
        input.latency,
        input.started,
        input.trace,
    );
    stream_or_response(
        input.client_stream_started,
        input.stream_sink,
        input.client_shape,
        input.model,
        "error",
        "upstream response exceeded gateway limit",
        response,
    )
}
