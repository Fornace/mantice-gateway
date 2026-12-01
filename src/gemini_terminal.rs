//! Shared Gemini terminal semantics for buffered and streamed delivery.
use crate::*;

pub fn reason(value: &Json) -> Option<&str> {
    value
        .get("candidates")
        .and_then(Json::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("finishReason"))
        .and_then(Json::as_str)
}

pub(crate) fn classify(reason: Option<&str>, tools: bool) -> Result<&'static str, Json> {
    match reason {
        Some("STOP") => Ok(if tools { "tool_calls" } else { "stop" }),
        Some("MAX_TOKENS") => Ok("length"),
        Some(
            "SAFETY"
            | "RECITATION"
            | "BLOCKLIST"
            | "PROHIBITED_CONTENT"
            | "SPII"
            | "IMAGE_SAFETY"
            | "IMAGE_PROHIBITED_CONTENT",
        ) => Err(error(reason, true)),
        _ => Err(error(reason, false)),
    }
}

pub fn prompt_rejection(value: &Json) -> Option<Json> {
    if let Some(block) = value
        .get("promptFeedback")
        .and_then(|v| v.get("blockReason"))
        .and_then(Json::as_str)
        .filter(|r| !r.is_empty() && *r != "BLOCK_REASON_UNSPECIFIED")
    {
        return Some(error(Some(block), true));
    }
    None
}

pub fn classify_response(
    value: &Json,
    tools: bool,
    prior_text: bool,
) -> Result<&'static str, Json> {
    if matches!(reason(value), Some("OTHER" | "LANGUAGE"))
        && (prior_text
            || !normalize::extract_response_text("gemini", value)
                .trim()
                .is_empty())
    {
        adapter_warnings::note(
            "Gemini reported an unfamiliar terminal; usable output was retained",
        );
        Ok(if tools { "tool_calls" } else { "stop" })
    } else {
        classify(reason(value), tools)
    }
}

pub fn rejection(value: &Json) -> Option<Json> {
    if let Some(error) =
        prompt_rejection(value).or_else(|| classify_response(value, false, false).err())
    {
        return Some(error);
    }
    for candidate in value
        .get("candidates")
        .and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .take(1)
    {
        for part in candidate
            .get("content")
            .and_then(|v| v.get("parts"))
            .and_then(Json::as_array)
            .unwrap_or(&[])
        {
            if let Some(call) = part.get("functionCall") {
                if call
                    .get("name")
                    .and_then(Json::as_str)
                    .is_none_or(|v| v.is_empty())
                    || call
                        .get("args")
                        .is_some_and(|v| !matches!(v, Json::Object(_)))
                {
                    return Some(object([
                        ("code", Json::string("upstream_invalid_tool_call")),
                        (
                            "message",
                            Json::string(
                                "Gemini function call requires a name and object arguments",
                            ),
                        ),
                    ]));
                }
            }
        }
    }
    if value
        .get("candidates")
        .and_then(Json::as_array)
        .is_some_and(|v| v.len() > 1)
    {
        adapter_warnings::note(
            "Gemini adapter returned the first candidate; additional candidates were omitted",
        );
    }
    None
}

fn error(reason: Option<&str>, policy: bool) -> Json {
    object([
        (
            "type",
            Json::string(if policy {
                "invalid_request_error"
            } else {
                "upstream_error"
            }),
        ),
        (
            "code",
            Json::string(if policy {
                "content_policy_violation"
            } else {
                "upstream_invalid_terminal"
            }),
        ),
        (
            "message",
            Json::string(format!(
                "Gemini terminal: {}",
                reason.unwrap_or("missing finishReason")
            )),
        ),
        (
            "upstream_finish_reason",
            reason.map(Json::string).unwrap_or(Json::Null),
        ),
    ])
}

pub(crate) fn normalize(provider_shape: &str, mut response: CurlResponse) -> CurlResponse {
    if provider_shape == "gemini" {
        normalize_payload(&mut response, |value| Ok(value));
    }
    response
}

/// Check the wire error envelope first, then the provider's candidate payload.
/// Keep successful response bytes untouched for downstream extraction.
pub fn normalize_payload(
    response: &mut CurlResponse,
    unpack: impl FnOnce(&Json) -> Result<&Json, String>,
) {
    if !(200..300).contains(&response.status) {
        return;
    }
    let Ok(parsed) = Json::parse(&response.body) else {
        return;
    };
    if let Some(error) = upstream_event_error::from_event(&parsed) {
        response.status = upstream_event_error::status(&error);
        response.content_type = "application/json".into();
        response.body = upstream_event_error::encode(error).into_bytes();
        return;
    }
    let value = match unpack(&parsed) {
        Ok(value) => value,
        Err(message) => {
            response.status = 502;
            response.content_type = "application/json".into();
            response.body = upstream_event_error::encode(object([
                ("code", Json::string("upstream_invalid_response")),
                ("message", Json::string(message)),
            ]))
            .into_bytes();
            return;
        }
    };
    let Some(error) = rejection(value) else {
        return;
    };
    let status = upstream_event_error::status(&error);
    let mut body = Json::object();
    body.insert("error".into(), error);
    if let Some(usage) = value.get("usageMetadata") {
        body.insert("usageMetadata".into(), usage.clone());
    }
    response.status = status;
    response.content_type = "application/json".into();
    response.body = Json::Object(body).encode().into_bytes();
}

#[cfg(test)]
mod tests;
