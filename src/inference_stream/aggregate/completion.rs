use super::*;
use crate::inference_stream::terminal;

pub(crate) fn failure_response(request: &[u8], body: &[u8]) -> Option<CurlResponse> {
    // Comments and empty events carry no payload; malformed data is a protocol
    // failure even when a later DONE would otherwise conceal the lost event.
    let mut frames = sse::Frames::new();
    let complete = frames.push(body);
    if frames.exceeded() {
        return Some(failure_body(sse::FRAME_TOO_LARGE));
    }
    for frame in complete {
        if let Some(payload) = crate::sse::payload(&String::from_utf8_lossy(&frame))
            && !payload.trim().is_empty()
            && payload.trim() != "[DONE]"
            && Json::parse(payload.as_bytes()).is_err()
        {
            return Some(failure_body("upstream stream contained invalid JSON data"));
        }
    }
    let mut failure = None;
    for event in data_events(body) {
        if let Some(error) = upstream_event_error::from_event(&event) {
            let status = upstream_event_error::status(&error);
            let encoded = upstream_event_error::encode(error).into_bytes();
            let policy = is_content_moderation_refusal(&encoded);
            let response = CurlResponse {
                status,
                content_type: "application/json".into(),
                retry_after: None,
                wire: None,
                body: encoded,
            };
            if policy {
                return Some(response);
            }
            failure = Some(response);
        }
    }
    if failure.is_some() {
        return failure;
    }
    let mut evidence = terminal::Terminal::new(request);
    evidence.observe(body);
    evidence.finish();
    evidence.failure().map(failure_body)
}

fn failure_body(reason: &str) -> CurlResponse {
    CurlResponse {
        status: 502,
        content_type: "application/json".into(),
        retry_after: None,
        wire: None,
        body: object([(
            "error",
            object([
                ("type", Json::string("upstream_error")),
                (
                    "code",
                    Json::string(if reason == terminal::TRUNCATED {
                        "upstream_stream_truncated"
                    } else {
                        "upstream_stream_failed"
                    }),
                ),
                ("message", Json::string(reason)),
            ]),
        )])
        .encode()
        .into_bytes(),
    }
}
