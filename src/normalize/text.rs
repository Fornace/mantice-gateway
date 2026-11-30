use crate::*;

pub fn extract_response_text(provider_shape: &str, response: &Json) -> String {
    match plugin::active_plugin()
        .response_shape(provider_shape)
        .unwrap_or(provider_shape)
    {
        "anthropic" => response
            .get("content")
            .and_then(Json::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| value.get("text").and_then(Json::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default(),
        "gemini" => response
            .get("candidates")
            .and_then(Json::as_array)
            .and_then(|values| values.first())
            .and_then(|value| value.get("content"))
            .and_then(|value| value.get("parts"))
            .and_then(Json::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter(|value| value.get("thought").and_then(Json::as_bool) != Some(true))
                    .filter_map(|value| value.get("text").and_then(Json::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default(),
        "bedrock" => response
            .get("output")
            .and_then(|value| value.get("message"))
            .and_then(|value| value.get("content"))
            .and_then(Json::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(|value| value.get("text").and_then(Json::as_str))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default(),
        _ => response
            .get("choices")
            .and_then(Json::as_array)
            .and_then(|values| values.first())
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(|message| message.get("content"))
                    .and_then(Json::as_str)
                    .or_else(|| value.get("text").and_then(Json::as_str))
            })
            .or_else(|| response.get("output_text").and_then(Json::as_str))
            .unwrap_or_default()
            .to_string(),
    }
}
