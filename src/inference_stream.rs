use super::*;
mod aggregate;
mod attempt;
mod buffered;
mod content_gate;
mod gemini_finish;
mod reasoning;
mod terminal;
pub(crate) use terminal::anthropic_error_terminal_stream;
mod transform;
pub(crate) mod usage_capture;
use transform::Transform;

/// Native relay admission. An Anthropic client may relay its own protocol
/// only when the prepared request IS the native anthropic passthrough
/// (direct && provider_shape "anthropic"): an Anthropic client routed to an
/// OpenAI-compatible provider would otherwise receive OpenAI frames on the
/// stream, so those requests keep the converted buffered path.
fn native_relay_admitted(
    delivery: DeliveryStrategy,
    shape: ClientShape,
    stream_requested: bool,
    prepared: &PreparedRequest,
    has_sink: bool,
) -> bool {
    delivery == DeliveryStrategy::Native
        && stream_requested
        && has_sink
        && matches!(
            shape,
            ClientShape::OpenAiChat | ClientShape::OpenAiResponses | ClientShape::Anthropic
        )
        && (prepared.direct
            || prepared.provider_shape == "openai-responses"
            || plugin::active_plugin().supports_stream_transform(prepared, shape) == Some(true))
        && (shape != ClientShape::Anthropic || native_anthropic(prepared, shape))
}

pub(super) struct Outcome {
    pub response: Result<CurlResponse, upstream_http::Error>,
    pub streaming: bool,
    pub committed: bool,
    pub started: bool,
    /// A failed or truncated stream, regardless of its successful HTTP status.
    pub upstream_failed: Option<String>,
    pub signature_error: Option<String>,
    /// Validated complete response, including terminals actually delivered in SSE.
    pub completed: bool,
    /// Retained upstream usage frames from a streamed attempt; empty for
    /// buffered attempts whose body already carries usage.
    pub usage_frames: Vec<u8>,
}

pub(super) struct Settings {
    pub shape: ClientShape,
    pub delivery: DeliveryStrategy,
    pub connect_timeout_ms: u64,
    pub limits: UpstreamHttpLimits,
    pub signature_scope: Option<String>,
}

impl Settings {
    pub(super) fn new(state: &AppState, shape: ClientShape, delivery: DeliveryStrategy) -> Self {
        Self {
            shape,
            delivery,
            connect_timeout_ms: state.upstream_connect_timeout_ms,
            limits: state.upstream_http_limits,
            signature_scope: None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn request_with_ownership(
    state: &AppState,
    prepared: &PreparedRequest,
    model: &str,
    config: &ProviderConfig,
    stream_requested: bool,
    settings: Settings,
    sink: &mut Option<ClientStreamSink<'_>>,
    job: Option<&response_jobs::Context>,
) -> Outcome {
    let scope = settings.signature_scope.clone();
    let mut collector =
        gemini_signatures::Collector::new(gemini_signatures::is_gemini(config, model));
    let mut signature_error = None;
    let has_sink = sink.is_some();
    let mut completion = session_recovery::terminal::Stream::new(&prepared.body);
    let mut outcome = {
        let mut gate = |status, content_type: &str, bytes: &[u8]| {
            if (200..300).contains(&status)
                && content_type.contains("text/event-stream")
                && let Err(error) = collector.push(bytes, &state.db, scope.as_deref())
            {
                signature_error = Some(error);
                return false;
            }
            let accepted = sink.as_mut().expect("client sink")(status, content_type, bytes);
            if accepted
                && (200..300).contains(&status)
                && content_type.contains("text/event-stream")
            {
                completion.push(bytes);
            }
            accepted
        };
        let mut guarded = has_sink.then_some(&mut gate as ClientStreamSink<'_>);
        match job {
            Some(job) => {
                response_jobs::request(state, prepared, config, job, stream_requested, &mut guarded)
            }
            None => request_or_buffered(
                state,
                prepared,
                model,
                config,
                stream_requested,
                settings,
                &mut guarded,
            ),
        }
    };
    // Frames only persist on [DONE], a terminal finish_reason or a completed
    // Responses envelope. A provider that closes a clean stream without any of
    // those would otherwise drop every signature it just produced, leaving the
    // next turn nothing to replay. Never flush a stream that failed part-way:
    // a half-seen call has no signature yet and is not evidence of one.
    if outcome.streaming
        && signature_error.is_none()
        && outcome.upstream_failed.is_none()
        && outcome
            .response
            .as_ref()
            .is_ok_and(|response| (200..300).contains(&response.status))
        && let Err(error) = collector.persist(&state.db, scope.as_deref())
    {
        signature_error = Some(error);
    }
    if job.is_some()
        && !outcome.streaming
        && let Ok(response) = &mut outcome.response
        && let Err(error) = gemini_signatures::harvest_response(
            &state.db,
            scope.as_deref(),
            response,
            gemini_signatures::is_gemini(config, model),
        )
    {
        signature_error = Some(error);
    }
    if signature_error.is_some() {
        outcome.signature_error = signature_error;
    }
    outcome.completed = outcome.upstream_failed.is_none()
        && outcome.signature_error.is_none()
        && outcome.response.as_ref().is_ok_and(|response| {
            (200..300).contains(&response.status)
                && if outcome.streaming && has_sink {
                    completion.successful()
                } else {
                    session_recovery::terminal::buffered_successful(
                        response.status,
                        &response.content_type,
                        &response.body,
                        &prepared.body,
                    )
                }
        });
    outcome
}

pub(super) fn request_or_buffered(
    state: &AppState,
    prepared: &PreparedRequest,
    model: &str,
    config: &ProviderConfig,
    stream_requested: bool,
    settings: Settings,
    sink: &mut Option<ClientStreamSink<'_>>,
) -> Outcome {
    let can_stream = native_relay_admitted(
        settings.delivery,
        settings.shape,
        stream_requested,
        prepared,
        sink.is_some(),
    );
    if can_stream {
        return attempt::request(
            state,
            prepared,
            model,
            config,
            settings,
            sink.as_mut().expect("stream sink"),
        );
    }
    let response = (plugin::TransportRequest {
        config,
        prepared,
        model,
        timeout_ms: config.timeout_ms,
        connect_timeout_ms: state.upstream_connect_timeout_ms,
        limits: state.upstream_http_limits,
    })
    .with_probe(&mut || sink.as_mut().is_none_or(|sink| sink(0, "", &[])));
    let response = if matches!(
        prepared.provider_shape.as_str(),
        "fal-ideogram-url"
            | "fal-ideogram-b64"
            | "fal-seedream-url"
            | "fal-seedream-b64"
            | "fal-flux3-url"
            | "fal-flux3-b64"
    ) {
        response.or_else(|error| match error {
            upstream_http::Error::Transport {
                phase: upstream_http::TransportPhase::Connect,
                ..
            }
            | upstream_http::Error::InvalidRequest(_) => Err(error),
            error => Ok(CurlResponse {
                status: 422,
                content_type: "application/json".into(),
                retry_after: None,
                wire: None,
                body: object([("error", Json::string(error.to_string()))])
                    .encode()
                    .into_bytes(),
            }),
        })
    } else {
        response
    };
    let response = response.map(responses_incomplete::normalize_buffered);
    let mut signature_error = None;
    let response = response.map(|mut response| {
        if let Err(error) = gemini_signatures::harvest_response(
            &state.db,
            settings.signature_scope.as_deref(),
            &mut response,
            gemini_signatures::is_gemini(config, model),
        ) {
            signature_error = Some(error);
        }
        response
    });
    // Delivery capabilities choose the outgoing request, not the actual reply's
    // format. A buffered request may still receive SSE from a compatible route.
    // Inspect/aggregate it before JSON validation so valid output is deliverable
    // and explicit stream errors cannot become misleading generic JSON failures.
    let response = if matches!(
        settings.shape,
        ClientShape::OpenAiChat
            | ClientShape::OpenAiCompletion
            | ClientShape::OpenAiResponses
            | ClientShape::Anthropic
    ) {
        response
            .and_then(|response| aggregate::buffer_sse(prepared, settings.shape, model, response))
    } else {
        response
    };
    Outcome {
        response: response.map(|response| {
            buffered::normalize(settings.shape, &prepared.provider_shape, response)
        }),
        streaming: false,
        committed: false,
        started: false,
        upstream_failed: None,
        signature_error,
        completed: false,
        usage_frames: Vec::new(),
    }
}

pub fn buffered_stream_failure(request: &[u8], body: &[u8]) -> Option<CurlResponse> {
    aggregate::failure_response(request, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(direct: bool, provider_shape: &str) -> PreparedRequest {
        PreparedRequest {
            url: "https://upstream.test".into(),
            method: "POST".into(),
            headers: Vec::new(),
            body: Vec::new(),
            direct,
            legacy_completion_chat_adapter: false,
            provider_shape: provider_shape.into(),
            adapter: None,
        }
    }

    #[test]
    fn anthropic_client_on_openai_provider_never_enters_native_relay() {
        // dd74c7c admitted any prepared.direct request: a direct OpenAI body
        // behind an Anthropic client would stream OpenAI frames. Converted
        // anthropic-client requests keep the buffered conversion path.
        let openai = prepared(true, "openai-chat");
        assert!(!native_relay_admitted(
            DeliveryStrategy::Native,
            ClientShape::Anthropic,
            true,
            &openai,
            true
        ));
    }

    #[test]
    fn anthropic_native_passthrough_enters_native_relay() {
        let native = prepared(true, "anthropic");
        assert!(native_relay_admitted(
            DeliveryStrategy::Native,
            ClientShape::Anthropic,
            true,
            &native,
            true
        ));
        // Non-direct or non-anthropic-provider bodies stay buffered.
        assert!(!native_relay_admitted(
            DeliveryStrategy::Native,
            ClientShape::Anthropic,
            true,
            &prepared(false, "anthropic"),
            true
        ));
    }

    #[test]
    fn openai_client_streaming_admission_is_unchanged() {
        let direct = prepared(true, "openai-chat");
        assert!(native_relay_admitted(
            DeliveryStrategy::Native,
            ClientShape::OpenAiChat,
            true,
            &direct,
            true
        ));
        let responses = prepared(false, "openai-responses");
        assert!(native_relay_admitted(
            DeliveryStrategy::Native,
            ClientShape::OpenAiResponses,
            true,
            &responses,
            true
        ));
        assert!(!native_relay_admitted(
            DeliveryStrategy::BufferedToStream,
            ClientShape::OpenAiChat,
            true,
            &direct,
            true
        ));
    }
}
