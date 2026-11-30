//! Canonical errors shared by native SSE, Responses-to-Chat and buffered readers.
//! Meta documents both nested response.failed and flat type:error events.
use crate::*;

pub fn from_event(event: &Json) -> Option<Json> {
    let nested = event
        .get("error")
        .filter(|e| matches!(e, Json::Object(_)))
        .or_else(|| {
            event
                .get("response")
                .and_then(|r| r.get("error"))
                .filter(|e| matches!(e, Json::Object(_)))
        });
    if let Some(error) = nested {
        return Some(error.clone());
    }
    let kind = event.get("type").and_then(Json::as_str).or_else(|| {
        if event.get("object").and_then(Json::as_str) != Some("response") {
            return None;
        }
        match event.get("status").and_then(Json::as_str) {
            Some("failed") => Some("response.failed"),
            Some("incomplete") => Some("response.incomplete"),
            _ => None,
        }
    });
    match kind {
        Some("error") => {
            let Json::Object(mut error) = event.clone() else {
                unreachable!()
            };
            // `type:error` names the SSE event, not an error classification.
            error.remove("type");
            Some(Json::Object(error))
        }
        Some("response.incomplete") => {
            let reason = event
                .get("response")
                .unwrap_or(event)
                .get("incomplete_details")
                .and_then(|d| d.get("reason"))
                .and_then(Json::as_str);
            if matches!(reason, Some("max_output_tokens" | "content_filter")) {
                None
            } else {
                Some(object([
                    ("code", Json::string("upstream_response_incomplete")),
                    (
                        "message",
                        Json::string(format!(
                            "upstream response incomplete: {}",
                            reason.unwrap_or("unknown reason")
                        )),
                    ),
                ]))
            }
        }
        Some("response.failed") => Some(object([
            ("code", Json::string("upstream_stream_failed")),
            (
                "message",
                Json::string("upstream response.failed omitted its error object"),
            ),
        ])),
        _ => None,
    }
}

pub fn code(error: &Json) -> &str {
    error
        .get("code")
        .and_then(Json::as_str)
        .or_else(|| error.get("type").and_then(Json::as_str))
        .unwrap_or("upstream_stream_failed")
}

pub fn message(error: &Json) -> &str {
    error
        .get("message")
        .and_then(Json::as_str)
        .unwrap_or("upstream stream reported a failure without a message")
}

pub fn encode(error: Json) -> String {
    object([("error", error)]).encode()
}

/// Equivalent status for a failure delivered inside a successful SSE transport.
/// Keep the original HTTP 200 in wire evidence; use this for failure routing.
pub fn status(error: &Json) -> u16 {
    match code(error) {
        "invalid_api_key" | "authentication_error" => 401,
        "billing_not_configured" | "billing_error" => 402,
        "rate_limit_exceeded"
        | "rate_limit_error"
        | "insufficient_quota"
        | "usage_limit_reached" => 429,
        "server_shutting_down" | "service_overloaded" | "backend_unavailable" => 503,
        "gateway_timeout" => 504,
        "server_error" => 500,
        _ => {
            let body = encode(error.clone()).into_bytes();
            if is_content_moderation_refusal(&body)
                || is_context_length_exceeded(&body)
                || is_modality_unsupported(&body)
                || error.get("type").and_then(Json::as_str) == Some("invalid_request_error")
                || code(error) == "invalid_prompt"
            {
                400
            } else {
                502
            }
        }
    }
}
