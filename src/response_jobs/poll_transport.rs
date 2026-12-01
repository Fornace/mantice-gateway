use super::*;

pub(super) struct Problem {
    pub code: &'static str,
    pub blocked: bool,
}

impl Problem {
    fn retry(code: &'static str) -> Self {
        Self {
            code,
            blocked: false,
        }
    }

    fn stop(code: &'static str) -> Self {
        Self {
            code,
            blocked: true,
        }
    }
}

pub(super) struct Received {
    pub http: upstream_http::Response,
    pub resource: Result<Json, Problem>,
}

/// Decode original wire snapshots without observing or adapting them. Only the
/// caller's lease-fenced accounting path may mutate the durable job or bill.
pub(super) fn request(
    state: &AppState,
    prepared: &PreparedRequest,
    timeout_ms: u64,
    upstream_id: &str,
) -> Result<Received, upstream_http::Error> {
    use upstream_http::{StreamControl as Control, StreamEvent as Event};
    let mut event_stream = false;
    let mut frames = sse::Frames::new();
    let mut resource = None;
    let mut problem = None;
    let mut sink = |event| match event {
        Event::Headers { content_type, .. } => {
            event_stream = content_type
                .split(';')
                .next()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream"));
            Control::Continue
        }
        Event::Data(bytes) if event_stream => {
            let complete = frames.push(&bytes);
            if frames.exceeded() {
                problem = Some(Problem::retry("retrieval_frame_too_large"));
                return Control::Complete;
            }
            for frame in complete {
                match snapshot(&frame, upstream_id, &mut resource) {
                    Ok(true) => return Control::Complete,
                    Ok(false) => {}
                    Err(error) => {
                        problem = Some(error);
                        return Control::Complete;
                    }
                }
            }
            Control::Continue
        }
        _ => Control::Continue,
    };
    let http = upstream_http::request_stream(
        "GET",
        &prepared.url,
        &prepared.headers,
        &[],
        // Each poll GET is a bounded observation even when the generation has
        // no deadline: zero takes the 5s ceiling, not an unlimited wait.
        timeout_policy::bounded_ms(timeout_ms, 5_000).max(250),
        state.upstream_connect_timeout_ms.min(3_000),
        state.upstream_http_limits,
        &mut sink,
    )?;
    frames.discard_pending();
    let resource = if event_stream {
        match problem {
            Some(error) => Err(error),
            None => resource.ok_or_else(|| Problem::retry("retrieval_missing_snapshot")),
        }
    } else {
        Json::parse(&http.body).map_err(|_| Problem::retry("retrieval_invalid_json"))
    };
    Ok(Received { http, resource })
}

fn snapshot(frame: &[u8], upstream_id: &str, latest: &mut Option<Json>) -> Result<bool, Problem> {
    let block =
        std::str::from_utf8(frame).map_err(|_| Problem::retry("retrieval_invalid_event"))?;
    let Some(payload) = sse::payload(block) else {
        return Ok(false);
    };
    if payload == "[DONE]" {
        return Ok(true);
    }
    let event =
        Json::parse(payload.as_bytes()).map_err(|_| Problem::retry("retrieval_invalid_event"))?;
    let evidence = event.get("response").unwrap_or(&event).encode();
    if is_content_moderation_refusal(evidence.as_bytes()) {
        return Err(Problem::stop("policy_refusal"));
    }
    if event
        .get("response")
        .and_then(|resource| resource.get("id"))
        .and_then(Json::as_str)
        .is_some_and(|id| id != upstream_id)
    {
        return Err(Problem::stop("invalid_resource"));
    }
    if event.get("type").and_then(Json::as_str) == Some("error") {
        return Err(Problem::retry("retrieval_stream_error"));
    }
    wire_format::validate_terminal(&event)
        .map_err(|_| Problem::retry("retrieval_invalid_event"))?;
    let terminal = matches!(
        event.get("type").and_then(Json::as_str),
        Some(
            "response.completed" | "response.failed" | "response.incomplete" | "response.cancelled"
        )
    );
    if let Some(resource) = event.get("response") {
        let id = resource.get("id").and_then(Json::as_str);
        if id.is_none() || resource.get("object").and_then(Json::as_str) != Some("response") {
            return Err(Problem::retry("retrieval_invalid_envelope"));
        }
        // Only an actual terminal event may supply a billable terminal snapshot.
        if !terminal
            && !matches!(
                resource.get("status").and_then(Json::as_str),
                Some("queued" | "in_progress")
            )
        {
            return Err(Problem::retry("retrieval_invalid_event"));
        }
        *latest = Some(resource.clone());
    }
    Ok(terminal)
}
