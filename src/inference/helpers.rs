use super::*;

/// Bookkeeping shared by every attempted route: failover counters, group
/// failover depth, and the largest advertised input limit seen so far.
pub(super) fn note_route_attempt(
    state: &AppState,
    candidate: &Candidate,
    model: &str,
    attempt: u64,
    first_route: bool,
    best_input_limit: &mut Option<u64>,
    trace: &Trace<'_>,
) {
    if !first_route {
        state.stats.failovers.fetch_add(1, Ordering::Relaxed);
        trace.failover(candidate, model, attempt);
    }
    if candidate.failover_depth > 0 {
        *state
            .stats
            .failover_groups
            .lock()
            .expect("stats lock")
            .entry(candidate.group.clone())
            .or_default() += 1;
    }
    if let Some(limit) = candidate.input_limit
        && best_input_limit.is_none_or(|current| limit > current)
    {
        *best_input_limit = Some(limit);
    }
}

pub(super) enum CapacityFailure {
    AllocationFailed,
    HeadersTooLarge,
}

pub(super) fn client_shape(path: &str) -> Option<ClientShape> {
    Some(match path {
        "/v1/chat/completions" => ClientShape::OpenAiChat,
        "/v1/completions" => ClientShape::OpenAiCompletion,
        "/v1/responses" => ClientShape::OpenAiResponses,
        "/v1/messages" => ClientShape::Anthropic,
        "/v1/embeddings" => ClientShape::Embeddings,
        "/v1/audio/speech" => ClientShape::AudioSpeech,
        "/v1/audio/transcriptions" => ClientShape::AudioTranscription,
        "/v1/images/edits" => ClientShape::ImageEdit,
        "/v1/images/generations" => ClientShape::ImageGeneration,
        "/v1/videos/generations" => ClientShape::VideoGeneration,
        "/v1/media/tasks" => ClientShape::MediaTask,
        "/v1/systemone" => ClientShape::SystemOne,
        _ => return None,
    })
}

pub(super) fn requested_model(
    shape: ClientShape,
    request: &HttpRequest,
    body: Option<&Json>,
    multipart_content_type: &Option<Result<String, String>>,
) -> Result<String, String> {
    if let Some(body) = body {
        return Ok(body
            .get("model")
            .and_then(Json::as_str)
            .unwrap_or(match shape {
                ClientShape::AudioSpeech => "elevenlabs/default",
                ClientShape::SystemOne => "systemone/default",
                _ => "openai/default",
            })
            .to_string());
    }
    let content_type = multipart_content_type
        .as_ref()
        .map(|result| result.as_ref().map_err(Clone::clone))
        .transpose()?;
    let Some(content_type) = content_type else {
        return Err("multipart content type is required".to_string());
    };
    multipart_model(&request.body, content_type)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn local_capacity_failure(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    provider_id: &str,
    requested_model: &str,
    upstream_model: &str,
    attempt: u64,
    token_hash: Option<String>,
    input_tokens: u64,
    latency: u64,
    started: Instant,
    trace: &Trace<'_>,
    status: u16,
    reason: &'static str,
    message: &'static str,
) -> HttpResponse {
    finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
    finish_deployment_request(
        &candidate.deployment,
        RequestHealthOutcome::Neutral,
        latency,
    );
    release_route_probe(state, route_key);
    trace.attempt_finished(candidate, upstream_model, attempt, reason, status, latency);
    record_failure(
        state,
        provider_id,
        requested_model,
        token_hash,
        status,
        started.elapsed(),
        input_tokens,
    );
    trace.finish(reason, status, started.elapsed());
    HttpResponse::error(status, message)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn capacity_failure(
    kind: CapacityFailure,
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    config_id: &str,
    requested_model: &str,
    upstream_model: &str,
    attempt: u64,
    token_hash: Option<String>,
    input_tokens: u64,
    latency: u64,
    started: Instant,
    trace: &Trace<'_>,
) -> HttpResponse {
    let (status, reason, message) = match kind {
        CapacityFailure::AllocationFailed => {
            (503, "local_capacity", "gateway memory capacity unavailable")
        }
        CapacityFailure::HeadersTooLarge => (
            502,
            "upstream_headers_too_large",
            "upstream headers exceeded gateway limit",
        ),
    };
    local_capacity_failure(
        state,
        candidate,
        route_key,
        config_id,
        requested_model,
        upstream_model,
        attempt,
        token_hash,
        input_tokens,
        latency,
        started,
        trace,
        status,
        reason,
        message,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn invalid_upstream_request(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    upstream_model: &str,
    attempt: u64,
    latency: u64,
    trace: &Trace<'_>,
    error: &str,
) -> String {
    finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
    finish_deployment_request(
        &candidate.deployment,
        RequestHealthOutcome::Neutral,
        latency,
    );
    release_route_probe(state, route_key);
    trace.attempt_finished(
        candidate,
        upstream_model,
        attempt,
        "invalid_upstream_request",
        0,
        latency,
    );
    let last_error = format!("invalid upstream request: {error}");
    trace.note(
        candidate,
        upstream_model,
        "preparation_failed",
        0,
        &last_error,
    );
    last_error
}

#[allow(clippy::too_many_arguments)]
pub(super) fn client_disconnected(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    provider_id: &str,
    requested_model: &str,
    model: &str,
    attempt: u64,
    token_hash: Option<String>,
    input_tokens: u64,
    latency: u64,
    started: Instant,
    trace: &Trace<'_>,
) -> HttpResponse {
    finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
    finish_deployment_request(
        &candidate.deployment,
        RequestHealthOutcome::Neutral,
        latency,
    );
    release_route_probe(state, route_key);
    record_failure(
        state,
        provider_id,
        requested_model,
        token_hash,
        499,
        started.elapsed(),
        input_tokens,
    );
    trace.attempt_finished(candidate, model, attempt, "client_disconnected", 0, latency);
    trace.finish_route(
        candidate,
        model,
        attempt,
        "client_disconnected",
        0,
        started.elapsed(),
    );
    HttpResponse {
        status: 0,
        content_type: String::new(),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

/// Close a client stream that already received bytes with a visible, terminal
/// error instead of a silent empty success. Chat clients get an OpenRouter-style
/// `error` frame plus a terminal chunk with an error `finish_reason` (the shape
/// stock clients such as pi turn into a failed turn); Responses clients get the
/// native `response.failed` event; Anthropic clients get `error` +
/// `message_stop` frames in their own protocol.
pub(super) fn close_client_stream(
    stream_sink: &mut Option<ClientStreamSink<'_>>,
    shape: ClientShape,
    model: &str,
    finish_reason: &str,
    message: &str,
) -> HttpResponse {
    let bounded: String = message.chars().take(240).collect();
    let terminal = match shape {
        ClientShape::OpenAiResponses => error_contract::responses_failed_event_body(
            "server_error",
            finish_reason,
            &bounded,
            None,
        ),
        ClientShape::Anthropic => inference_stream::anthropic_error_terminal_stream(&bounded),
        _ => responses_chat_stream::ResponsesChatStream::error_terminal_stream(
            model,
            finish_reason,
            &bounded,
        ),
    };
    (stream_sink.as_mut().expect("stream sink"))(200, "text/event-stream", &terminal);
    HttpResponse {
        status: 0,
        content_type: String::new(),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

pub(super) fn stream_or_response(
    started: bool,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
    shape: ClientShape,
    model: &str,
    finish_reason: &str,
    message: &str,
    response: HttpResponse,
) -> HttpResponse {
    if started {
        if let Some(terminal) = responses_incomplete::rejection_terminal(&response, shape, model) {
            (stream_sink.as_mut().expect("stream sink"))(200, "text/event-stream", &terminal);
            return HttpResponse {
                status: 0,
                content_type: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
            };
        }
        close_client_stream(stream_sink, shape, model, finish_reason, message)
    } else {
        response
    }
}

pub(super) fn complete_stream(
    committed: bool,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
    shape: ClientShape,
    model: &str,
    message: &str,
) -> HttpResponse {
    if committed {
        HttpResponse {
            status: 0,
            content_type: String::new(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    } else {
        close_client_stream(stream_sink, shape, model, "error", message)
    }
}

/// SSE comments are invisible to clients, so only visible data frames commit a
/// stream. An empty upstream stream that only produced heartbeats can still fail
/// over; the client simply sees the next candidate's events in the same stream.
pub(super) fn stream_empty_completion_is_retryable(can_stream: bool, committed: bool) -> bool {
    can_stream && !committed
}

/// The output ceiling a capability repair should aim at: what the client asked
/// for, else the deployment's own override.
pub(super) fn repair_output_limit(body: Option<&Json>, candidate: &Candidate) -> Option<u64> {
    body.and_then(requested_max_output_tokens)
        .or_else(|| deployment_output_override(&candidate.deployment.config.params))
}

/// Snapshot of a candidate provider's config for this attempt, so the attempt
/// works from a stable copy rather than holding the lock across the request.
pub(crate) fn provider_config(candidate: &Candidate) -> ProviderConfig {
    candidate
        .provider
        .config
        .read()
        .expect("provider config lock")
        .clone()
}
