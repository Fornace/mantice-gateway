use crate::*;

pub fn tool_calls(response: &Json) -> Option<Json> {
    let parts = response
        .get("candidates")?
        .as_array()?
        .first()?
        .get("content")?
        .get("parts")?
        .as_array()?;
    let calls: Vec<Json> = parts
        .iter()
        .filter_map(|part| {
            let function = part.get("functionCall")?;
            let name = function.get("name").and_then(Json::as_str)?;
            let id = function
                .get("id")
                .and_then(Json::as_str)
                .map(str::to_string)
                .unwrap_or_else(gemini_signatures::unique_call_id);
            let arguments = function
                .get("args")
                .cloned()
                .unwrap_or_else(|| Json::Object(Json::object()))
                .encode();
            let mut call = Json::object();
            call.insert("id".to_string(), Json::string(id));
            call.insert("type".to_string(), Json::string("function"));
            call.insert(
                "function".to_string(),
                object([
                    ("name", Json::string(name)),
                    ("arguments", Json::string(arguments)),
                ]),
            );
            if let Some(signature) = part.get("thoughtSignature").and_then(Json::as_str) {
                call.insert("thought_signature".to_string(), Json::string(signature));
            }
            Some(Json::Object(call))
        })
        .collect();
    (!calls.is_empty()).then_some(Json::Array(calls))
}

pub(super) fn reasoning_details(response: &Json) -> Option<Json> {
    let parts = response
        .get("candidates")?
        .as_array()?
        .first()?
        .get("content")?
        .get("parts")?
        .as_array()?;
    let mut details = Vec::new();
    for (index, part) in parts.iter().enumerate() {
        let signature = part.get("thoughtSignature").and_then(Json::as_str);
        if part.get("thought").and_then(Json::as_bool) == Some(true)
            && let Some(text) = part.get("text").and_then(Json::as_str)
        {
            let mut detail = Json::object();
            detail.insert("type".to_string(), Json::string("reasoning.text"));
            detail.insert(
                "id".to_string(),
                Json::string(format!("gemini-thought-{index}")),
            );
            detail.insert("text".to_string(), Json::string(text));
            if let Some(signature) = signature {
                detail.insert("signature".to_string(), Json::string(signature));
            }
            details.push(Json::Object(detail));
        } else if let Some(signature) = signature {
            details.push(object([
                ("type", Json::string("reasoning.encrypted")),
                ("id", Json::string(format!("gemini-signature-{index}"))),
                ("format", Json::string("google-gemini-v1")),
                ("data", Json::string(signature)),
            ]));
        }
    }
    (!details.is_empty()).then_some(Json::Array(details))
}

pub(super) fn usage(response: &Json) -> Option<Json> {
    usage_metadata(response.get("usageMetadata")?)
}

pub fn usage_metadata(metadata: &Json) -> Option<Json> {
    let prompt = metadata
        .get("promptTokenCount")
        .and_then(Json::as_u64)
        .unwrap_or(0);
    let candidate = metadata
        .get("candidatesTokenCount")
        .and_then(Json::as_u64)
        .unwrap_or(0);
    let thoughts = metadata
        .get("thoughtsTokenCount")
        .and_then(Json::as_u64)
        .unwrap_or(0);
    let total = metadata
        .get("totalTokenCount")
        .and_then(Json::as_u64)
        .unwrap_or(prompt.saturating_add(candidate).saturating_add(thoughts));
    Some(object([
        ("prompt_tokens", Json::number(prompt)),
        (
            "prompt_tokens_details",
            object([(
                "cached_tokens",
                Json::number(
                    metadata
                        .get("cachedContentTokenCount")
                        .and_then(Json::as_u64)
                        .unwrap_or(0),
                ),
            )]),
        ),
        (
            "completion_tokens",
            Json::number(candidate.saturating_add(thoughts)),
        ),
        ("total_tokens", Json::number(total)),
        (
            "completion_tokens_details",
            object([("reasoning_tokens", Json::number(thoughts))]),
        ),
    ]))
}

pub fn finish_reason(response: &Json, has_tool_calls: bool) -> &'static str {
    gemini_terminal::classify_response(response, has_tool_calls, false).unwrap_or("error")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response() -> Json {
        object([(
            "candidates",
            Json::Array(vec![object([
                (
                    "content",
                    object([(
                        "parts",
                        Json::Array(vec![
                            object([
                                ("thought", Json::Bool(true)),
                                ("text", Json::string("internal")),
                            ]),
                            object([
                                (
                                    "functionCall",
                                    object([
                                        ("name", Json::string("lookup")),
                                        ("id", Json::string("call-1")),
                                        ("args", object([("q", Json::string("pi"))])),
                                    ]),
                                ),
                                ("thoughtSignature", Json::string("opaque")),
                            ]),
                        ]),
                    )]),
                ),
                ("finishReason", Json::string("STOP")),
            ])]),
        )])
    }

    #[test]
    fn maps_tool_calls_and_preserves_reasoning_signature() {
        let response = response();
        let calls = tool_calls(&response).expect("tool calls");
        assert_eq!(
            calls
                .as_array()
                .and_then(|calls| calls.first())
                .and_then(|call| call.get("id"))
                .and_then(Json::as_str),
            Some("call-1")
        );
        let details = reasoning_details(&response).expect("reasoning details");
        assert!(details.as_array().is_some_and(|values| {
            values.iter().any(|detail| {
                detail.get("type").and_then(Json::as_str) == Some("reasoning.encrypted")
                    && detail.get("data").and_then(Json::as_str) == Some("opaque")
            })
        }));
        assert_eq!(finish_reason(&response, true), "tool_calls");
    }
}
