//! Responses aggregation requires an operation terminal, not a Chat DONE sentinel.
use super::*;

#[derive(Default)]
struct Message {
    parts: BTreeMap<u64, (String, String)>,
}

pub(super) fn body(body: &[u8], model: &str) -> Result<Json, String> {
    let mut terminal = None;
    let mut opaque_outputs = std::collections::BTreeSet::new();
    let mut items = BTreeMap::new();
    let mut messages = BTreeMap::<u64, Message>::new();
    for event in data_events(body) {
        let kind = event
            .get("type")
            .and_then(Json::as_str)
            .ok_or("Responses event requires a type")?;
        if terminal.is_some()
            && (kind.ends_with(".delta")
                || kind.ends_with(".done")
                || kind == "response.output_item.added")
        {
            return Err("Responses output arrived after operation terminal".into());
        }
        match Some(kind) {
            Some("response.output_text.delta" | "response.refusal.delta") => {
                let index = event_index(&event, "output_index")?;
                let part = event_index(&event, "content_index")?;
                let value = event
                    .get("delta")
                    .and_then(Json::as_str)
                    .ok_or("Responses delta must be a string")?;
                let target = messages
                    .entry(index)
                    .or_default()
                    .parts
                    .entry(part)
                    .or_default();
                if event.get("type").and_then(Json::as_str) == Some("response.refusal.delta") {
                    target.1.push_str(value);
                } else {
                    target.0.push_str(value);
                }
            }
            Some("response.output_text.done" | "response.refusal.done") => {
                let index = event_index(&event, "output_index")?;
                let part = event_index(&event, "content_index")?;
                let refusal =
                    event.get("type").and_then(Json::as_str) == Some("response.refusal.done");
                let key = if refusal { "refusal" } else { "text" };
                let value = event
                    .get(key)
                    .and_then(Json::as_str)
                    .ok_or("Responses final text must be a string")?;
                let target = messages
                    .entry(index)
                    .or_default()
                    .parts
                    .entry(part)
                    .or_default();
                let emitted = if refusal {
                    &mut target.1
                } else {
                    &mut target.0
                };
                if !value.starts_with(emitted.as_str()) {
                    return Err("Responses final text conflicts with deltas".into());
                }
                *emitted = value.to_string();
            }
            Some("response.output_item.done") => {
                let index = event_index(&event, "output_index")?;
                let item = event
                    .get("item")
                    .filter(|v| v.as_object().is_some())
                    .ok_or("Responses final item must be an object")?;
                if items.get(&index).is_some_and(|previous| previous != item) {
                    return Err("conflicting Responses output items".into());
                }
                items.insert(index, item.clone());
            }
            Some(kind @ ("response.completed" | "response.incomplete")) => {
                let response = event
                    .get("response")
                    .filter(|v| v.as_object().is_some())
                    .ok_or("Responses terminal requires a response object")?;
                let expected = if kind == "response.completed" {
                    "completed"
                } else {
                    "incomplete"
                };
                if response.get("status").and_then(Json::as_str) != Some(expected) {
                    return Err("Responses terminal status is missing or inconsistent".into());
                }
                if terminal
                    .as_ref()
                    .is_some_and(|previous| previous != response)
                {
                    return Err("conflicting Responses terminal envelopes".into());
                }
                terminal = Some(response.clone());
            }
            Some(kind)
                if kind.ends_with(".delta")
                    || (kind == "response.output_item.added"
                        && event
                            .get("item")
                            .and_then(|item| item.get("type"))
                            .and_then(Json::as_str)
                            != Some("message")) =>
            {
                opaque_outputs.insert(event_index(&event, "output_index")?);
            }
            _ => {}
        }
    }
    let mut complete = terminal.ok_or("Responses stream ended without an operation terminal")?;
    if let Some(output) = complete.get("output") {
        let output = output
            .as_array()
            .ok_or("Responses terminal output must be an array")?;
        if opaque_outputs
            .iter()
            .any(|index| output.get(*index as usize).is_none())
        {
            extensions::warn(
                "Provider omitted some structured output; kept the available response.",
            );
        }
        for (index, message) in &messages {
            let item = output
                .get(*index as usize)
                .ok_or("Responses terminal omitted observed output")?;
            validate_message(item, message)?;
        }
        for (index, observed) in &items {
            if !output
                .get(*index as usize)
                .is_some_and(|final_item| contains(observed, final_item))
            {
                return Err("Responses terminal conflicts with final output item".into());
            }
        }
        return Ok(complete);
    }
    if opaque_outputs
        .iter()
        .any(|index| !items.contains_key(index))
    {
        extensions::warn("Some structured output had no final item and could not be retained.");
    }
    if messages.is_empty()
        && items.is_empty()
        && let Some(text) = complete.get("output_text").and_then(Json::as_str)
        && !text.is_empty()
    {
        messages.entry(0).or_default().parts.entry(0).or_default().0 = text.to_string();
    }
    for (index, message) in messages {
        if let Some(item) = items.get(&index) {
            validate_message(item, &message)?;
            continue;
        }
        let mut content = vec![];
        for (_, (text, refusal)) in message.parts {
            if !text.is_empty() {
                content.push(object([
                    ("type", Json::string("output_text")),
                    ("text", Json::string(text)),
                ]));
            }
            if !refusal.is_empty() {
                content.push(object([
                    ("type", Json::string("refusal")),
                    ("refusal", Json::string(refusal)),
                ]));
            }
        }
        items.insert(
            index,
            object([
                ("type", Json::string("message")),
                ("role", Json::string("assistant")),
                ("content", Json::Array(content)),
            ]),
        );
    }
    if let Json::Object(fields) = &mut complete {
        fields
            .entry("object".into())
            .or_insert_with(|| Json::string("response"));
        fields
            .entry("model".into())
            .or_insert_with(|| Json::string(model));
        fields.insert("output".into(), Json::Array(items.into_values().collect()));
    }
    Ok(complete)
}

fn event_index(event: &Json, field: &str) -> Result<u64, String> {
    match event.get(field) {
        None => Ok(0),
        Some(value) => value
            .as_u64()
            .ok_or_else(|| format!("Responses {field} must be an unsigned integer")),
    }
}

fn validate_message(item: &Json, message: &Message) -> Result<(), String> {
    for (part_index, (text, refusal)) in &message.parts {
        let part = item
            .get("content")
            .and_then(Json::as_array)
            .and_then(|parts| parts.get(*part_index as usize));
        for (key, observed) in [("text", text), ("refusal", refusal)] {
            if !observed.is_empty()
                && !part
                    .and_then(|p| p.get(key))
                    .and_then(Json::as_str)
                    .is_some_and(|final_text| final_text.starts_with(observed))
            {
                return Err("Responses final item conflicts with text deltas".into());
            }
        }
    }
    Ok(())
}

fn contains(observed: &Json, final_value: &Json) -> bool {
    match (observed, final_value) {
        (Json::Object(observed), Json::Object(final_value)) => {
            observed.iter().all(|(key, value)| {
                final_value
                    .get(key)
                    .is_some_and(|final_part| contains(value, final_part))
            })
        }
        (Json::Array(observed), Json::Array(final_value)) => {
            observed.len() == final_value.len()
                && observed
                    .iter()
                    .zip(final_value)
                    .all(|(a, b)| contains(a, b))
        }
        _ => observed == final_value,
    }
}
