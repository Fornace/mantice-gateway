//! Ordinary upstream HTTP rejection health and terminal delivery.
use super::*;

pub(super) struct Rejection<'a, 's> {
    pub settlement: &'a settlement::Settlement<'a>,
    pub config: &'a ProviderConfig,
    pub route_generation: u64,
    pub requested_model: &'a str,
    pub token_hash: Option<&'a str>,
    pub input_tokens: u64,
    pub more_candidates: bool,
    pub stream_started: bool,
    pub stream_sink: &'a mut Option<ClientStreamSink<'s>>,
    pub client_shape: ClientShape,
}

/// Mutable route-loop state the repair step may rewrite before the loop
/// continues on a repaired request.
pub(super) struct RecoverInput<'a, 's> {
    pub rejection: Rejection<'a, 's>,
    pub candidates: &'a mut Vec<Candidate>,
    pub index: usize,
    pub body: &'a mut Option<Json>,
    pub misses: &'a mut outcome::Misses,
}

/// A non-2xx upstream response: bounded capability repair may rewrite the
/// request and continue the route loop; otherwise this is an ordinary
/// rejection for health accounting and terminal delivery. `None` continues
/// the route loop.
pub(super) fn recover_then_handle(
    input: RecoverInput<'_, '_>,
    response: CurlResponse,
    last_error: &mut String,
) -> Option<HttpResponse> {
    let RecoverInput {
        rejection,
        candidates,
        index,
        body,
        misses,
    } = input;
    let s = rejection.settlement;
    let repair = rejection_repair::Rejection {
        state: s.state,
        candidate: s.candidate,
        route_key: s.route_key,
        model: s.model,
        attempt: s.attempt,
        latency: s.latency,
        response: &response,
        trace: s.trace,
    };
    *last_error = upstream_http::error_body_prefix(&response.body);
    if let Some(recovered) = repair.recover(candidates, index, body) {
        match recovered {
            rejection_repair::Recovery::ContentPolicy => misses.note_policy(&response.body),
            rejection_repair::Recovery::Context => misses.context += 1,
            rejection_repair::Recovery::Modality(kinds) => misses.note_modality(kinds),
            rejection_repair::Recovery::Retry => {}
        }
        return None;
    }
    handle(rejection, response)
}

pub(super) fn handle(input: Rejection<'_, '_>, response: CurlResponse) -> Option<HttpResponse> {
    let s = input.settlement;
    let reason = record_http_failure(
        s.candidate,
        s.model,
        s.attempt,
        s.latency,
        &response,
        s.trace,
    );
    // An upstream schema rejection belongs to this route, including the last
    // candidate. Exhaustion composes the gateway error with every attempt; a
    // raw final 400 would incorrectly blame the caller for our wire translation.
    if route_shape_rejection(response.status)
        && (input.more_candidates || response.status != 413)
        && !is_content_moderation_refusal(&response.body)
        && !unreadable_error_envelope(&response.body)
    {
        release_route_probe(s.state, s.route_key);
        return None;
    }
    if retryable_http_rejection(&response) {
        handle_http_rejection(
            s.state,
            s.candidate,
            s.route_key,
            input.route_generation,
            &response,
            input.config,
            input.token_hash,
            input.requested_model,
            s.attempt,
            reason,
            s.trace,
        );
        return None;
    }
    close_route_circuit(s.state, s.route_key);
    record_failure(
        s.state,
        &input.config.id,
        input.requested_model,
        input.token_hash.map(str::to_owned),
        response.status,
        s.started.elapsed(),
        input.input_tokens,
    );
    s.trace.finish_route(
        s.candidate,
        s.model,
        s.attempt,
        reason,
        response.status,
        s.started.elapsed(),
    );
    Some(stream_or_response(
        input.stream_started,
        input.stream_sink,
        input.client_shape,
        s.model,
        "error",
        "upstream request failed",
        upstream_rejection_response(response),
    ))
}
