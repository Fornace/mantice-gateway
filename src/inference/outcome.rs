//! Terminal outcomes for a request that ran out of candidate routes, and
//! settlement for one that succeeded.

use super::*;
use crate::live_events::trace::Trace;
use std::time::Instant;

mod exhausted;
pub(super) use exhausted::{Misses, routes_exhausted};

/// Context for a 2xx upstream response.
pub(super) struct Success<'a> {
    pub(super) state: &'a Arc<AppState>,
    pub(super) config_id: &'a str,
    pub(super) candidate: &'a Candidate,
    pub(super) route: (&'a RouteKey, u64),
    pub(super) model: &'a str,
    pub(super) requested_model: &'a str,
    pub(super) token_hash: Option<&'a str>,
    pub(super) principal: &'a ApiPrincipal,
    pub(super) gateway_task_id: Option<&'a str>,
    pub(super) attempt: u64,
    pub(super) latency: u64,
    pub(super) started: Instant,
    pub(super) input_tokens: u64,
    pub(super) client_shape: ClientShape,
    pub(super) stream_requested: bool,
    pub(super) can_stream: bool,
    pub(super) stream_committed: bool,
    pub(super) client_stream_started: bool,
    pub(super) upstream_failed: Option<String>,
    pub(super) more_candidates: bool,
    pub(super) request: Option<&'a Json>,
}

/// Settle a 2xx response: fail over if the completion is empty, otherwise record
/// health and usage and hand back the client-facing response.
///
/// `Err` carries the `last_error` for the caller's retry path; `Ok` is the response
/// to return.
pub(super) fn success(
    input: Success<'_>,
    prepared: PreparedRequest,
    response: CurlResponse,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
    trace: &Trace<'_>,
) -> Result<HttpResponse, String> {
    let Success {
        state,
        config_id,
        candidate,
        route: (route_key, route_generation),
        model,
        requested_model,
        token_hash,
        attempt,
        principal,
        gateway_task_id,
        latency,
        started,
        input_tokens,
        client_shape,
        stream_requested,
        can_stream,
        stream_committed,
        client_stream_started,
        upstream_failed,
        more_candidates,
        request,
    } = input;
    let require_metering = metering::required(request);
    let reasoning = reasoning_receipt(
        request,
        &candidate.deployment.config.params,
        &candidate.deployment.config.provider_id,
        model,
        &prepared,
        &candidate.deployment.config.id,
    );
    // A 2xx whose stream ended in an upstream terminal failure (response.failed /
    // error) is a failure, not a success: keep route health neutral (the upstream
    // answered), fail over while uncommitted, and never record a silent success.
    let hosted_empty = !stream_committed
        && response_content::has_server_tools(&prepared.body)
        && !response_has_usable_content(client_shape, &prepared, &response);
    let upstream_failed = upstream_failed.or_else(|| hosted_empty.then(||
        "upstream hosted-tool operation returned no usable output; automatic replay suppressed".to_string()));
    if let Some(reason) = upstream_failed {
        finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
        finish_deployment_request(
            &candidate.deployment,
            RequestHealthOutcome::Neutral,
            latency,
        );
        let error = Json::parse(reason.as_bytes())
            .ok()
            .and_then(|event| upstream_event_error::from_event(&event));
        let status = error
            .as_ref()
            .map(upstream_event_error::status)
            .unwrap_or(502);
        // Quota and credential failures apply beyond this request. Transient
        // stream failures stay request-scoped: a draining server instance does
        // not invalidate every other instance serving the same model.
        if error.is_some() && matches!(status, 401..=403 | 429) {
            open_route_circuit(
                state,
                route_key,
                route_generation,
                status,
                &reason,
                response.retry_after.as_deref(),
                CircuitTrigger {
                    token_hash,
                    request_id: trace.request_id(),
                    deployment_id: &candidate.deployment.config.id,
                    requested_model,
                    attempt,
                    failover_depth: candidate.failover_depth,
                    transport_code: 0,
                    reason: "upstream_stream_failed",
                },
            );
        } else {
            release_route_probe(state, route_key);
        }
        trace.note(candidate, model, "attempted", status, &reason);
        trace.attempt_finished(
            candidate,
            model,
            attempt,
            "upstream_stream_failed",
            status,
            latency,
        );
        let hosted_failure = response_content::has_server_tools(&prepared.body);
        if stream_committed || hosted_failure {
            record_failure(
                state,
                config_id,
                requested_model,
                token_hash.map(str::to_string),
                status,
                started.elapsed(),
                input_tokens,
            );
            trace.finish_route(
                candidate,
                model,
                attempt,
                "upstream_stream_failed",
                status,
                started.elapsed(),
            );
            if !stream_committed && hosted_failure {
                return Ok(HttpResponse::error(502, reason));
            }
            // The streaming layer already owns client output. Never replay it
            // or write a second HTTP response after commitment.
            return Ok(HttpResponse {
                status: 0,
                content_type: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
            });
        }
        return Err(reason);
    }
    if !stream_committed
        && fail_over_empty_completion(
            state,
            client_shape,
            &prepared,
            &response,
            candidate,
            route_key,
            model,
            attempt,
            latency,
            more_candidates,
            stream_empty_completion_is_retryable(can_stream, stream_committed),
            trace,
        )
    {
        let reason = "upstream returned an empty completion".to_string();
        trace.note(candidate, model, "attempted", 200, &reason);
        return Err(reason);
    }
    finish_provider_request(&candidate.provider, RequestHealthOutcome::Success, latency);
    finish_deployment_request(
        &candidate.deployment,
        RequestHealthOutcome::Success,
        latency,
    );
    close_route_circuit(state, route_key);
    let usage = normalized_usage(&response.body, &response.content_type, input_tokens);
    // Compare explicit total input with the prepared wire request, not the
    // original request or billing fallbacks. This remains a heuristic.
    note_response_input(route_key, &prepared, &response);
    let (prices, _) = batches::context::sync_prices(&candidate.deployment.config);
    let cost_usd = usage_cost(usage, prices.input, prices.cached_input, prices.output);
    let mut upstream_usage = false;
    crate::usage::visit_responses(&response.body, &response.content_type, |value| {
        upstream_usage |= usage_from_json(value).is_some();
    });
    let billing = metering::receipt(
        trace.request_id(),
        candidate,
        model,
        usage,
        cost_usd,
        upstream_usage,
        false, // Execute attaches the single authoritative attempt report after normalization.
    );
    trace.attempt_finished(
        candidate,
        model,
        attempt,
        "upstream_success",
        response.status,
        latency,
    );
    trace.finish_route(
        candidate,
        model,
        attempt,
        "upstream_success",
        response.status,
        started.elapsed(),
    );
    if can_stream {
        // The last candidate produced an empty stream: end with a visible
        // error terminal, never the silent empty-success terminal.
        return Ok(complete_stream(
            stream_committed,
            stream_sink,
            client_shape,
            model,
            "upstream returned an empty completion",
        ));
    }
    let mut response = response;
    if client_shape == ClientShape::VideoGeneration
        && let Some(task_id) = gateway_task_id
    {
        let config = candidate
            .provider
            .config
            .read()
            .expect("provider config lock")
            .clone();
        response.body = match video_tasks::register_from_response(
            state,
            &config,
            &response.body,
            principal,
            task_id,
        ) {
            Ok(body) => body,
            Err(response) => return Ok(response),
        };
    }
    if client_shape == ClientShape::MediaTask
        && let Some(task_id) = gateway_task_id
    {
        let provider_id = candidate
            .provider
            .config
            .read()
            .expect("provider config lock")
            .id
            .clone();
        response.body = crate::media_tasks::register_from_response(
            &state.media_tasks,
            &provider_id,
            &response.body,
            principal,
            task_id,
        );
    }
    let native = native_anthropic(&prepared, client_shape);
    let mut normalized = inference_normalize::normalize(
        state,
        client_shape,
        stream_requested,
        can_stream,
        prepared,
        response,
        requested_model,
    );
    // Native Anthropic responses are the client's own protocol: metering and
    // reasoning stay header-form; body-field injection would corrupt the
    // verbatim Anthropic message (F9).
    // This answer may be about content the model never perceived. The
    // transcript marker told the model; this tells the client.
    modality_bridge::declare(trace.request_id(), &mut normalized);
    metering::attach(&mut normalized, billing, require_metering && !native);
    normalized
        .headers
        .push(("X-Mantice-Reasoning".into(), reasoning.encode()));
    if !native && let Ok(Json::Object(mut fields)) = Json::parse(&normalized.body) {
        fields.insert("mantice_reasoning".into(), reasoning);
        normalized.body = Json::Object(fields).encode().into_bytes();
    }
    Ok(stream_or_response(
        client_stream_started,
        stream_sink,
        client_shape,
        model,
        "error",
        "buffered response could not be delivered after stream start",
        normalized,
    ))
}
