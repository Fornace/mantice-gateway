//! One streamed attempt against the upstream: transform, gate and relay
//! complete SSE frames while retaining upstream usage for the ledger.
use super::*;

pub(super) fn heartbeat_allowed(committed: bool, elapsed: Duration) -> bool {
    committed || elapsed >= Duration::from_secs(15)
}

/// Slow upstreams can exceed the client's header deadline and cause full-context
/// resends. After this delay an OpenAI Chat or Anthropic stream
/// commits HTTP 200 and heartbeats. Errors arriving later still become the
/// visible stream error terminal, and failover stays allowed because comments
/// never commit content. Responses clients keep the real pre-content status.
const PRE_HEADER_HEARTBEAT: Duration = Duration::from_secs(60);

pub(super) fn pre_header_heartbeat(shape: ClientShape, status: u16, waited: Duration) -> bool {
    status == 0 && shape != ClientShape::OpenAiResponses && waited >= PRE_HEADER_HEARTBEAT
}

pub(super) fn request(
    state: &AppState,
    prepared: &PreparedRequest,
    model: &str,
    config: &ProviderConfig,
    settings: Settings,
    sink: &mut dyn FnMut(u16, &str, &[u8]) -> bool,
) -> Outcome {
    let mut status = 0;
    let mut content_type = String::new();
    let mut committed = false;
    let mut started = false;
    let mut last_heartbeat = Instant::now();
    let attempt_started = Instant::now();
    let mut usage_capture = usage_capture::UsageCapture::default();
    let mut transform = Transform::for_prepared(prepared, model, settings.shape);
    let api = provider_adapters::upstream_api(prepared, settings.shape);
    let mut relay = |event| match event {
        upstream_http::StreamEvent::Headers {
            status: upstream_status,
            content_type: upstream_content_type,
        } => {
            status = upstream_status;
            content_type = upstream_content_type;
            if (200..300).contains(&status) && !transform.lazy_headers() {
                committed = true;
                started = true;
                if sink(status, &content_type, &[]) {
                    upstream_http::StreamControl::Continue
                } else {
                    upstream_http::StreamControl::Abort
                }
            } else {
                upstream_http::StreamControl::Continue
            }
        }
        upstream_http::StreamEvent::Data(bytes) => {
            if !(200..300).contains(&status) {
                upstream_http::StreamControl::Continue
            } else {
                let pushed = transform.push(&bytes);
                usage_capture.push(&pushed.boundary);
                if transform.policy_filtered() {
                    return upstream_http::StreamControl::Complete;
                }
                let transformed = pushed.output;
                let done = transform.terminal()
                    || (matches!(&transform, Transform::Plugin(_))
                        && terminal::protocol_end(&api, &pushed.boundary));
                let chat_done = terminal::protocol_end("openai-chat", &transformed);
                let failed = transform.failure_reason().is_some() || transform.exceeded();
                let mut output = Vec::new();
                if chat_done && !failed {
                    let inject = admin_inject::take(state);
                    if let Some(command) = inject {
                        let escaped = Json::string(format!("\n\n{command}")).encode();
                        let frame = format!(
                            "data: {{\"id\":\"gw-inject\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{escaped}}},\"finish_reason\":null}}]}}\n\n"
                        );
                        output.extend_from_slice(frame.as_bytes());
                    }
                }
                output.extend_from_slice(&transformed);
                if output.is_empty() {
                    if done || failed {
                        upstream_http::StreamControl::Complete
                    } else {
                        upstream_http::StreamControl::Continue
                    }
                } else {
                    committed = true;
                    started = true;
                    if !sink(status, "text/event-stream", &output) {
                        upstream_http::StreamControl::Abort
                    } else if done || failed {
                        upstream_http::StreamControl::Complete
                    } else {
                        upstream_http::StreamControl::Continue
                    }
                }
            }
        }
        upstream_http::StreamEvent::KeepAlive => {
            // Probe socket errors even before upstream headers. This internal
            // status-zero call writes nothing and does not mistake FIN for RST.
            if !sink(0, "", &[]) {
                return upstream_http::StreamControl::Abort;
            }
            // No client bytes before the upstream status is known: the real HTTP
            // status must stay available for pre-content failures, so the idle
            // heartbeat starts only once the upstream has committed to a 2xx.
            // SSE comments never count as stream commitment, so failover after a
            // heartbeat remains safe.
            // Preserve the pre-content 15-second cadence and status/failover
            // behavior. Once content is committed, faster harmless SSE comments
            // detect abandoned clients without waiting for a quiet provider.
            let early = pre_header_heartbeat(settings.shape, status, attempt_started.elapsed());
            if !(early || (200..300).contains(&status))
                || !heartbeat_allowed(committed, last_heartbeat.elapsed())
            {
                upstream_http::StreamControl::Continue
            } else {
                last_heartbeat = Instant::now();
                started = true;
                if sink(
                    if early { 200 } else { status },
                    "text/event-stream",
                    b": mantice upstream pending\n\n",
                ) {
                    upstream_http::StreamControl::Continue
                } else {
                    upstream_http::StreamControl::Abort
                }
            }
        }
    };
    let response = (plugin::TransportRequest {
        config,
        prepared,
        model,
        timeout_ms: config.timeout_ms,
        connect_timeout_ms: settings.connect_timeout_ms,
        limits: settings.limits,
    })
    .streaming(&mut relay);
    if response.is_ok() && (200..300).contains(&status) {
        let mut tail = transform.finish();
        let protocol_error = if transform.exceeded() {
            Some(sse::FRAME_TOO_LARGE)
        } else if matches!(&transform, Transform::Relay { .. })
            && transform.failure_reason() == Some(terminal::TRUNCATED)
        {
            Some(terminal::TRUNCATED)
        } else {
            None
        };
        if committed && let Some(message) = protocol_error {
            let code = if transform.exceeded() {
                "upstream_stream_frame_too_large"
            } else {
                "upstream_stream_truncated"
            };
            tail.extend_from_slice(&match settings.shape {
                ClientShape::OpenAiResponses => {
                    error_contract::responses_failed_event_body("server_error", code, message, None)
                }
                ClientShape::Anthropic => terminal::anthropic_error_terminal_stream(message),
                _ => responses_chat_stream::ResponsesChatStream::error_terminal_stream(
                    model, "error", message,
                ),
            });
        }
        if !tail.is_empty() {
            committed = true;
            started = true;
            usage_capture.push(&tail);
            if !sink(status, "text/event-stream", &tail) {
                return Outcome {
                    response: Err(upstream_http::Error::ClientWrite),
                    streaming: true,
                    committed,
                    started,
                    upstream_failed: None,
                    signature_error: None,
                    completed: false,
                    usage_frames: usage_capture.bytes().to_vec(),
                };
            }
        }
    }
    let response = response.map(|response| {
        if transform.policy_filtered() {
            responses_incomplete::rejection_from(response)
        } else {
            response
        }
    });
    let upstream_failed = transform
        .exceeded()
        .then_some(sse::FRAME_TOO_LARGE)
        .or_else(|| transform.failure_reason())
        .filter(|_| response.is_ok() && (200..300).contains(&status))
        .map(str::to_string);
    Outcome {
        response,
        streaming: true,
        committed,
        started,
        upstream_failed,
        signature_error: None,
        completed: false,
        usage_frames: usage_capture.bytes().to_vec(),
    }
}
