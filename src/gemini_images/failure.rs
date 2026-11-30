//! Failed provider output remains inspectable and never becomes a retryable success.
use super::*;

pub(super) fn failed_response(value: &Json, message: &str) -> HttpResponse {
    let mut images = Vec::new();
    if let Some(candidates) = value.get("candidates").and_then(Json::as_array) {
        for candidate in candidates {
            if let Some(parts) = candidate
                .get("content")
                .and_then(|content| content.get("parts"))
                .and_then(Json::as_array)
            {
                for part in parts {
                    if part.get("thought").and_then(Json::as_bool) == Some(true) {
                        continue;
                    }
                    if let Some(inline) = part.get("inlineData").or_else(|| part.get("inline_data"))
                        && let Some(data) = inline.get("data").and_then(Json::as_str)
                        && !data.is_empty()
                    {
                        let mut entry = Json::object();
                        entry.insert("b64_json".into(), Json::string(data));
                        if let Some(mime) =
                            inline.get("mimeType").or_else(|| inline.get("mime_type"))
                        {
                            entry.insert("mime_type".into(), mime.clone());
                        }
                        images.push(Json::Object(entry));
                    }
                }
            }
        }
    }
    let mut response = HttpResponse::json(
        422,
        object([
            (
                "error",
                object([
                    ("type", Json::string("image_delivery_error")),
                    ("code", Json::string("gemini_image_response_invalid")),
                    ("message", Json::string(message)),
                    ("retryable", Json::Bool(false)),
                    ("upstream_started", Json::Bool(true)),
                ]),
            ),
            ("data", Json::Array(images)),
            ("provider_response", value.clone()),
        ]),
    );
    response
        .headers
        .push(("x-should-retry".into(), "false".into()));
    response
}
