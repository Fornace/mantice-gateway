use crate::*;

pub(super) fn chat_chunk_reasoning_delta(value: &Json) -> Option<&str> {
    value
        .get("choices")?
        .as_array()?
        .first()?
        .get("delta")?
        .get("reasoning_content")
        .and_then(Json::as_str)
        .filter(|text| !text.is_empty())
}

pub(super) fn responses_reasoning_delta(value: &Json) -> Option<&str> {
    match value.get("type").and_then(Json::as_str) {
        Some("response.reasoning_summary_text.delta" | "response.reasoning_text.delta") => value
            .get("delta")
            .and_then(Json::as_str)
            .filter(|text| !text.is_empty()),
        _ => None,
    }
}
