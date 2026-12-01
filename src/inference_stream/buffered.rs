//! Validate buffered completion envelopes before success accounting or delivery.
use crate::*;

pub(super) fn normalize(
    shape: ClientShape,
    provider_shape: &str,
    mut response: CurlResponse,
) -> CurlResponse {
    plugin::active_plugin().normalize_upstream(provider_shape, &mut response);
    // Validate the actual wire format. A plugin can map its inner payload
    // to Gemini for extraction while keeping a different outer envelope.
    let mut response = gemini_terminal::normalize(provider_shape, response);
    if !(200..300).contains(&response.status)
        || !matches!(
            shape,
            ClientShape::OpenAiChat
                | ClientShape::OpenAiCompletion
                | ClientShape::OpenAiResponses
                | ClientShape::Anthropic
        )
    {
        return response;
    }
    let value = match Json::parse(&response.body) {
        Ok(value @ Json::Object(_)) => value,
        Ok(_) => {
            return invalid(
                "upstream_invalid_response",
                "upstream completion must be a JSON object",
                response,
            );
        }
        Err(_) => return invalid("upstream_invalid_json", "invalid upstream JSON", response),
    };
    let explicit_error = value.get("error").is_some_and(|error| error != &Json::Null)
        || value.get("type").and_then(Json::as_str) == Some("error")
        || (value.get("object").and_then(Json::as_str) == Some("response")
            && value.get("status").and_then(Json::as_str) == Some("failed"));
    if explicit_error {
        // Preserve the provider's error envelope and existing semantic handling.
        // A policy refusal is never turned into an availability retry.
        response.status = if is_content_moderation_refusal(&response.body)
            || is_context_length_exceeded(&response.body)
            || is_modality_unsupported(&response.body)
        {
            400
        } else {
            502
        };
    }
    response
}

fn invalid(code: &str, message: &str, response: CurlResponse) -> CurlResponse {
    CurlResponse {
        status: 502,
        content_type: "application/json".into(),
        retry_after: None,
        wire: response.wire,
        body: object([(
            "error",
            object([
                ("type", Json::string("upstream_error")),
                ("code", Json::string(code)),
                ("message", Json::string(message)),
            ]),
        )])
        .encode()
        .into_bytes(),
    }
}
