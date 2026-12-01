use super::*;

pub(super) struct MappedFrame {
    bytes: Vec<u8>,
    pub(super) event: Option<Json>,
}

/// This transport owns one provider operation. It never replays a generation.
pub(super) fn request_once(
    state: &AppState,
    prepared: &PreparedRequest,
    config: &ProviderConfig,
    context: &Context,
    streaming: bool,
    sink: &mut Option<ClientStreamSink<'_>>,
    stream_adapter: &mut provider_adapters::StreamAdapter,
) -> inference_stream::Outcome {
    use upstream_http::{StreamControl as Control, StreamEvent as Event};
    let mut status = 0;
    let mut event_stream = false;
    let mut frames = sse::Frames::new();
    let mut committed = false;
    let mut failure = None;
    let mut buffered = Vec::new();
    let mut buffered_events = wire_format::BufferedEvents::default();
    let mut last_heartbeat = Instant::now();
    let mut usage_capture = inference_stream::usage_capture::UsageCapture::default();
    let api = provider_adapters::upstream_api(prepared, ClientShape::OpenAiResponses);
    let mut relay = |event| match event {
        Event::Headers {
            status: value,
            content_type,
        } => {
            status = value;
            event_stream = content_type
                .split(';')
                .next()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("text/event-stream"));
            Control::Continue
        }
        Event::Data(bytes) if event_stream && (200..300).contains(&status) => {
            let complete = frames.push(&bytes);
            if frames.exceeded() {
                failure = Some(sse::FRAME_TOO_LARGE.into());
                return Control::Complete;
            }
            for frame in complete {
                // Retain usage at the parsed upstream boundary, before mapping
                // or delivery suppression can drop the frame: accounting must
                // see the provider's own counts even for suppressed events.
                usage_capture.push(&frame);
                if !streaming {
                    match buffered_events.push(state, context, &frame, stream_adapter, &api) {
                        Ok(true) => return Control::Complete,
                        Ok(false) => continue,
                        Err(error) => {
                            failure = Some(error);
                            return Control::Complete;
                        }
                    }
                }
                let mapped = map_frame(state, context, &frame, stream_adapter, &api);
                let MappedFrame { bytes, event } = match mapped {
                    Ok(Some(mapped)) => mapped,
                    Ok(None) => continue,
                    Err(error) => {
                        failure = Some(error);
                        return Control::Complete;
                    }
                };
                if let Some(sink) = sink.as_mut() {
                    if !sink(status, "text/event-stream", &bytes) {
                        return Control::Abort;
                    }
                    committed = true;
                } else {
                    if buffered.try_reserve(bytes.len()).is_err() {
                        failure = Some("mapped Responses stream allocation failed".into());
                        return Control::Complete;
                    }
                    buffered.extend_from_slice(&bytes);
                }
                if let Some(event) = event {
                    if let Some(error) = upstream_event_error::from_event(&event) {
                        failure = Some(upstream_event_error::encode(error));
                    } else if matches!(
                        event.get("type").and_then(Json::as_str),
                        Some("response.failed" | "response.cancelled")
                    ) {
                        failure = Some("upstream Responses job did not complete".into());
                    }
                    context.delivered(&event);
                    if terminal_event(&event) {
                        context.mark_terminal();
                        return Control::Complete;
                    }
                }
            }
            Control::Continue
        }
        Event::KeepAlive => {
            if let Some(sink) = sink.as_mut() {
                if !sink(0, "", &[]) {
                    return Control::Abort;
                }
                if committed && last_heartbeat.elapsed() >= Duration::from_secs(10) {
                    last_heartbeat = Instant::now();
                    if !sink(
                        status,
                        "text/event-stream",
                        b": mantice response job pending\n\n",
                    ) {
                        return Control::Abort;
                    }
                }
            }
            Control::Continue
        }
        _ => Control::Continue,
    };
    let mut response = upstream_http::request_stream(
        &prepared.method,
        &prepared.url,
        &prepared.headers,
        &prepared.body,
        config.timeout_ms,
        state.upstream_connect_timeout_ms,
        state.upstream_http_limits,
        &mut relay,
    );
    frames.discard_pending();
    if let Ok(response) = &response
        && is_content_moderation_refusal(&response.body)
        && let Err(error) = context.halt_recovery(state)
    {
        failure = Some(error);
    }
    let mut synthesized = false;
    let mut client_failed = false;
    if let Ok(response) = &mut response
        && (200..300).contains(&response.status)
    {
        if streaming && event_stream {
            response.body = buffered;
            if !context.terminal() && failure.is_none() {
                failure = Some(
                    "background Responses stream interrupted; retrieve the existing response"
                        .into(),
                );
            }
        } else if let Some(policy) = buffered_events.policy.take() {
            response.status = policy.status;
            response.content_type = policy.content_type;
            response.body = policy.body;
        } else if failure.is_none() {
            let value = if event_stream {
                buffered_events
                    .resource
                    .take()
                    .ok_or_else(|| "Responses event stream has no resource snapshot".into())
            } else {
                Json::parse(&response.body).and_then(|mut value| {
                    context.map_response(state, &mut value)?;
                    wire_format::adapt_resource(prepared, &api, value)
                })
            };
            match value {
                Ok(value) if streaming => {
                    if matches!(
                        value.get("status").and_then(Json::as_str),
                        Some("failed" | "cancelled")
                    ) {
                        failure = Some("upstream Responses job did not complete".into());
                    }
                    // A JSON snapshot streamed to the client also carries
                    // provider usage, captured before the synthesized write.
                    let usage = format!("data: {}\n\n", value.encode());
                    usage_capture.push(usage.as_bytes());
                    match wire_format::snapshot_stream(value, context) {
                        Ok((bytes, terminal)) => {
                            synthesized = true;
                            response.content_type = "text/event-stream".into();
                            if let Some(sink) = sink.as_mut() {
                                if sink(status, "text/event-stream", &bytes) {
                                    committed = true;
                                } else {
                                    client_failed = true;
                                }
                                response.body.clear();
                            } else {
                                response.body = bytes;
                            }
                            if !client_failed {
                                context.snapshot_delivered();
                                if terminal {
                                    context.mark_terminal();
                                }
                            }
                        }
                        Err(error) => failure = Some(error),
                    }
                }
                Ok(value) => {
                    response.content_type = "application/json".into();
                    response.body = value.encode().into_bytes();
                }
                Err(error) => failure = Some(error),
            }
        }
    }
    if client_failed {
        response = Err(upstream_http::Error::ClientWrite);
    }
    inference_stream::Outcome {
        response,
        streaming: streaming && (event_stream || synthesized),
        committed,
        started: committed,
        upstream_failed: failure,
        signature_error: None,
        completed: false,
        usage_frames: usage_capture.bytes().to_vec(),
    }
}

pub(super) fn map_frame(
    state: &AppState,
    context: &Context,
    frame: &[u8],
    adapter: &mut provider_adapters::StreamAdapter,
    api: &str,
) -> Result<Option<MappedFrame>, String> {
    let block = std::str::from_utf8(frame).map_err(|_| "invalid UTF-8 in Responses event")?;
    let Some(payload) = sse::payload(block) else {
        let mut bytes = frame.to_vec();
        bytes.extend_from_slice(b"\n\n");
        return Ok(Some(MappedFrame { bytes, event: None }));
    };
    let mut value = Json::parse(payload.as_bytes())?;
    let evidence = value.get("response").unwrap_or(&value).encode();
    let policy = is_content_moderation_refusal(evidence.as_bytes());
    if policy {
        context.halt_recovery(state)?;
    }
    if !context.should_deliver(&value) {
        return Ok(None);
    }
    wire_format::validate_terminal(&value)?;
    if let Some(response) = value.get_mut("response") {
        context.map_response(state, response)?;
    } else if context.reference().is_none()
        && value.get("type").and_then(Json::as_str) != Some("error")
    {
        return Err("Responses stream has no owned resource ID before output".into());
    }
    let sequence = value.get("sequence_number").cloned();
    let kind = value.get("type").cloned();
    let lifecycle = ["object", "status"].map(|field| {
        value
            .get("response")
            .and_then(|resource| resource.get(field))
            .cloned()
    });
    let resource_id = value
        .get("response")
        .and_then(|response| response.get("id"))
        .cloned();
    let terminal = terminal_event(&value);
    if !policy {
        let result = adapter.apply(&mut value, api);
        if value.get("sequence_number") != sequence.as_ref()
            || value.get("type") != kind.as_ref()
            || ["object", "status"].map(|field| {
                value
                    .get("response")
                    .and_then(|resource| resource.get(field))
                    .cloned()
            }) != lifecycle
            || value
                .get("response")
                .and_then(|response| response.get("id"))
                != resource_id.as_ref()
            || terminal != terminal_event(&value)
        {
            return Err("stream adapter changed Responses lifecycle identity".into());
        }
        if result.suppress {
            if resource_id.is_some() || terminal {
                return Err("stream adapter suppressed Responses lifecycle".into());
            }
            context.delivered(&value);
            return Ok(None);
        }
    }
    let mut output = String::new();
    for line in block.lines().filter(|line| sse::data_value(line).is_none()) {
        output.push_str(line);
        output.push('\n');
    }
    output.push_str("data: ");
    output.push_str(&value.encode());
    output.push_str("\n\n");
    Ok(Some(MappedFrame {
        bytes: output.into_bytes(),
        event: Some(value),
    }))
}

fn terminal_event(event: &Json) -> bool {
    matches!(
        event.get("type").and_then(Json::as_str),
        Some(
            "response.completed"
                | "response.failed"
                | "response.incomplete"
                | "response.cancelled"
                | "error"
        )
    )
}
