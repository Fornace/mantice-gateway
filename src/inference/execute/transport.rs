//! Settle transport errors before choosing whether this request can be replanned.
use super::*;

pub(super) fn parts(error: upstream_http::Error) -> (i32, String, upstream_http::TransportPhase) {
    match error {
        upstream_http::Error::Transport {
            code,
            message,
            phase,
            ..
        } => (code, message, phase),
        _ => unreachable!("retirement settled before provider transport errors"),
    }
}

pub(super) struct DisconnectInput<'a> {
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
}

pub(super) fn disconnected(input: DisconnectInput<'_>) -> HttpResponse {
    helpers::client_disconnected(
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
    )
}

pub(super) struct TransportInput<'a, 's> {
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
    pub(super) stream_committed: bool,
    pub(super) code: i32,
    pub(super) message: &'a str,
    pub(super) phase: upstream_http::TransportPhase,
    pub(super) route_generation: u64,
}

/// A keep-alive comment is not committed content. Once real output is
/// committed, send a terminal error; otherwise settle route health and report
/// whether this attempt submitted zero bytes.
pub(super) fn settle(input: TransportInput<'_, '_>) -> Result<(String, bool), HttpResponse> {
    if input.stream_committed {
        return Err(streaming_transport_failure(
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
            input.stream_sink,
            input.client_shape,
            input.code,
            input.message,
            input.phase,
            input.route_generation,
        ));
    }
    let error = transport_failure(
        input.state,
        input.candidate,
        input.route_key,
        input.model,
        input.requested_model,
        input.attempt,
        input.token_hash.as_deref(),
        input.latency,
        input.trace,
        input.code,
        input.message,
        input.phase,
        input.route_generation,
        input.phase.is_route_health_evidence(),
    );
    Ok((error, input.phase == upstream_http::TransportPhase::Connect))
}
