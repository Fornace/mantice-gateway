use crate::*;

pub fn canonical_messages(
    shape: ClientShape,
    body: &Json,
) -> Result<Vec<CanonicalMessage>, String> {
    let mut messages = Vec::new();
    if let Some(system) = body.get("system").and_then(Json::as_str) {
        messages.push(CanonicalMessage {
            role: "system".to_string(),
            content: system.to_string(),
        });
    }
    match shape {
        ClientShape::OpenAiChat | ClientShape::Anthropic => {
            for value in body
                .get("messages")
                .and_then(Json::as_array)
                .ok_or("messages array is required")?
            {
                messages.push(CanonicalMessage {
                    role: value
                        .get("role")
                        .and_then(Json::as_str)
                        .unwrap_or("user")
                        .to_string(),
                    content: json_content_text(value.get("content").unwrap_or(&Json::Null)),
                });
            }
        }
        ClientShape::OpenAiCompletion => messages.push(CanonicalMessage {
            role: "user".to_string(),
            content: body
                .get("prompt")
                .map(json_content_text)
                .unwrap_or_default(),
        }),
        ClientShape::MediaTask => messages.push(CanonicalMessage {
            role: "user".to_string(),
            content: body
                .get("prompt")
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_string(),
        }),
        ClientShape::OpenAiResponses => match body.get("input").unwrap_or(&Json::Null) {
            Json::String(text) => messages.push(CanonicalMessage {
                role: "user".to_string(),
                content: text.clone(),
            }),
            Json::Array(values) => {
                for value in values {
                    messages.push(CanonicalMessage {
                        role: value
                            .get("role")
                            .and_then(Json::as_str)
                            .unwrap_or("user")
                            .to_string(),
                        content: json_content_text(value.get("content").unwrap_or(&Json::Null)),
                    });
                }
            }
            _ => return Err("responses input must be string or array".to_string()),
        },
        ClientShape::Embeddings
        | ClientShape::AudioSpeech
        | ClientShape::AudioTranscription
        | ClientShape::ImageEdit
        | ClientShape::ImageGeneration
        | ClientShape::VideoGeneration => {
            return Err("provider does not support requested modality".to_string());
        }
        // A System One request carries one state and named questions, never a
        // message list. Rejecting here keeps a route that needs a rewrite from
        // silently treating a question set as a conversation.
        ClientShape::SystemOne => {
            return Err("systemone carries questions, not messages".to_string());
        }
    }
    Ok(messages)
}

pub fn json_content_text(value: &Json) -> String {
    match value {
        Json::String(value) => value.clone(),
        Json::Array(values) => values
            .iter()
            .filter_map(|value| {
                value
                    .get("text")
                    .and_then(Json::as_str)
                    .or_else(|| value.get("content").and_then(Json::as_str))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        value => value.encode(),
    }
}
