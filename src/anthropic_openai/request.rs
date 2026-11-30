use super::*;
use crate::adapter_warnings::note;
mod content;
mod messages;
mod tools;

const PASSTHROUGH: &[&str] = &[
    "max_tokens",
    "temperature",
    "top_p",
    "stream",
    "require_metering",
    "max_cost_usd",
];

pub(crate) fn empty_object() -> Json {
    object([] as [(&str, Json); 0])
}

/// Preserve supported content; route compatibility takes priority over optional fields.
pub fn anthropic_to_openai_chat(body: &Json) -> Result<Json, String> {
    if body.get("thinking").is_some() {
        note("Skipped unsupported Anthropic thinking controls");
    }
    if body.as_object().is_some_and(|fields| {
        fields.keys().any(|key| {
            !PASSTHROUGH.contains(&key.as_str())
                && ![
                    "model",
                    "messages",
                    "system",
                    "tools",
                    "tool_choice",
                    "thinking",
                    "stop_sequences",
                ]
                .contains(&key.as_str())
        })
    }) {
        note("Skipped unsupported Anthropic request options");
    }
    let messages = messages::messages(body)?;
    let mut out = vec![
        (
            "model",
            body.get("model")
                .cloned()
                .unwrap_or_else(|| Json::string("default")),
        ),
        ("messages", Json::Array(messages)),
    ];
    for &key in PASSTHROUGH {
        if let Some(value) = body.get(key) {
            out.push((key, value.clone()));
        }
    }
    if let Some(stop) = body.get("stop_sequences") {
        let stops = stop
            .as_array()
            .ok_or("Anthropic stop_sequences must be an array")?;
        if stops
            .iter()
            .any(|value| value.as_str().is_none_or(str::is_empty))
        {
            return Err("Anthropic stop_sequences must contain nonempty strings".into());
        }
        out.push(("stop", stop.clone()));
    }
    tools::append(body, &mut out)?;
    Ok(object(out))
}

/// Conversion failures are client errors; never fall back to a different protocol.
pub(crate) fn to_upstream_openai(
    client_shape: ClientShape,
    body: Option<Json>,
) -> Result<(ClientShape, Option<Json>), String> {
    if client_shape != ClientShape::Anthropic {
        return Ok((client_shape, body));
    }
    let mut converted =
        anthropic_to_openai_chat(body.as_ref().ok_or("Anthropic request body is required")?)?;
    if let Json::Object(fields) = &mut converted {
        fields.insert("stream".into(), Json::Bool(false));
    }
    Ok((ClientShape::OpenAiChat, Some(converted)))
}

#[cfg(test)]
mod tests;
