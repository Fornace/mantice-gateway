//! Preserve structured Responses rejection and content-filter termination.
use crate::*;

pub(crate) fn filtered(value: &Json) -> bool {
    let response = match value.get("type").and_then(Json::as_str) {
        Some("response.incomplete") => value.get("response"),
        _ if value.get("object").and_then(Json::as_str) == Some("response")
            && value.get("status").and_then(Json::as_str) == Some("incomplete") =>
        {
            Some(value)
        }
        _ => None,
    };
    response
        .and_then(|value| value.get("incomplete_details"))
        .and_then(|details| details.get("reason"))
        .and_then(Json::as_str)
        == Some("content_filter")
}

fn error() -> Json {
    object([
        ("type", Json::string("invalid_request_error")),
        ("code", Json::string("content_policy_violation")),
        (
            "message",
            Json::string("upstream response incomplete: content_filter"),
        ),
        ("param", Json::Null),
    ])
}

pub(crate) fn failed_event(event: &Json) -> Option<Json> {
    if !filtered(event) || event.get("type").and_then(Json::as_str) != Some("response.incomplete") {
        return None;
    }
    let Json::Object(mut root) = event.clone() else {
        return None;
    };
    let Some(Json::Object(response)) = root.get_mut("response") else {
        return None;
    };
    response.insert("status".into(), Json::string("failed"));
    response.insert("error".into(), error());
    root.insert("type".into(), Json::string("response.failed"));
    Some(Json::Object(root))
}

pub(crate) fn is_policy_failure(event: &Json) -> bool {
    upstream_event_error::from_event(event)
        .as_ref()
        .and_then(|error| error.get("code"))
        .and_then(Json::as_str)
        == Some("content_policy_violation")
}

pub(crate) fn rejection() -> CurlResponse {
    CurlResponse {
        status: 400,
        content_type: "application/json".into(),
        retry_after: None,
        wire: None,
        body: object([("error", error())]).encode().into_bytes(),
    }
}

/// Keep actionable rejection evidence when HTTP headers are already committed.
pub(crate) fn rejection_terminal(
    response: &HttpResponse,
    shape: ClientShape,
    model: &str,
) -> Option<Vec<u8>> {
    let body = Json::parse(&response.body).ok()?;
    let error = body.get("error")?;
    let code = error.get("code")?.as_str()?;
    let event_code = match code {
        "content_policy_violation" => "invalid_prompt",
        "request_too_large"
            if error
                .get("details")
                .and_then(|d| d.get("retry_after"))
                .is_some() =>
        {
            "rate_limit_exceeded"
        }
        "request_too_large" => "context_length_exceeded",
        _ => return None,
    };
    let message = error.get("message")?.as_str()?;
    Some(match shape {
        ClientShape::OpenAiResponses => error_contract::responses_failed_event_body(
            event_code,
            code,
            message,
            error.get("details").cloned(),
        ),
        _ => responses_chat_stream::ResponsesChatStream::error_terminal_stream_with_code(
            model, "error", code, message,
        ),
    })
}

pub fn normalize_buffered(response: CurlResponse) -> CurlResponse {
    if !(200..300).contains(&response.status) {
        return response;
    }
    if let Ok(value) = Json::parse(&response.body) {
        return if filtered(&value) {
            rejection_from(response)
        } else if let Some(error) = upstream_event_error::from_event(&value) {
            CurlResponse {
                status: upstream_event_error::status(&error),
                content_type: "application/json".to_string(),
                body: upstream_event_error::encode(error).into_bytes(),
                ..response
            }
        } else {
            response
        };
    }
    for frame in sse::Frames::new().push(&response.body) {
        let Some(payload) = sse::payload(&String::from_utf8_lossy(&frame)) else {
            continue;
        };
        if Json::parse(payload.as_bytes()).is_ok_and(|value| filtered(&value)) {
            return rejection_from(response);
        }
    }
    response
}

pub(crate) fn rejection_from(response: CurlResponse) -> CurlResponse {
    let mut failure = rejection();
    failure.wire = response.wire;
    failure
}
