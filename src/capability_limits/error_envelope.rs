//! Classify structured error fields, never a truncated JSON/request echo.
use crate::*;

const MAX_BYTES: usize = 64 * 1024;

pub(super) fn parse(body: &[u8]) -> Option<Json> {
    if body.len() > MAX_BYTES {
        return None;
    }
    Json::parse_with_depth_limit(body, 64).ok()
}

pub(super) fn code(value: &Json) -> Option<&Json> {
    value
        .get("error")
        .and_then(|error| error.get("code"))
        .or_else(|| value.get("code"))
}

/// Metadata only: never retain arbitrary code/message text or nested echoes.
/// Shares the classifier's parser limits and exact field precedence.
pub(crate) fn evidence(body: &[u8]) -> Json {
    let parsed = parse(body);
    let selected = parsed.as_ref().and_then(code);
    let source = if parsed
        .as_ref()
        .and_then(|value| value.get("error"))
        .and_then(|error| error.get("code"))
        .is_some()
    {
        "error.code"
    } else if selected.is_some() {
        "code"
    } else {
        "absent"
    };
    let state = if body.len() > MAX_BYTES {
        "over_limit"
    } else if parsed.is_some() {
        "parsed_json"
    } else if looks_structured(body) {
        "unreadable_structured"
    } else {
        "unstructured"
    };
    object([
        ("state", Json::string(state)),
        ("code_source", Json::string(source)),
        (
            "code_json_sha256",
            selected
                .map(|value| Json::string(sha256_hex(value.encode().as_bytes())))
                .unwrap_or(Json::Null),
        ),
        (
            "recognized_policy_code",
            super::policy_codes::from_code(selected)
                .recognized_code()
                .map(Json::string)
                .unwrap_or(Json::Null),
        ),
    ])
}

fn looks_structured(body: &[u8]) -> bool {
    matches!(
        body.iter().find(|byte| !byte.is_ascii_whitespace()),
        Some(b'{' | b'[' | b'"')
    )
}

pub(crate) fn unreadable(body: &[u8]) -> bool {
    looks_structured(body) && parse(body).is_none()
}

pub(crate) fn policy_body(body: &[u8]) -> String {
    if parse(body).is_some() {
        // Used only after policy classification, until safe public evidence is
        // constructed. Never re-truncate an envelope and lose its exact code.
        String::from_utf8_lossy(body).into_owned()
    } else {
        upstream_http::error_body_prefix(body)
    }
}

pub(super) fn text(body: &[u8]) -> String {
    let parsed = parse(body);
    let message = parsed.as_ref().and_then(|value| {
        value
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Json::as_str)
            .or_else(|| value.get("message").and_then(Json::as_str))
            .or_else(|| value.get("error").and_then(Json::as_str))
            .or_else(|| value.as_str())
    });
    if let Some(message) = message {
        return upstream_http::error_body_prefix(message.as_bytes());
    }
    if parsed.is_some() || looks_structured(body) {
        // Unknown, oversized or malformed structured data is not prose. In
        // particular, do not let a request echo become policy/context evidence.
        return String::new();
    }
    upstream_http::error_body_prefix(body)
}
