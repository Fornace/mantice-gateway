//! Capture buffered provider replies before adapters discard vendor metadata.
use super::*;

pub(crate) fn harvest_response(
    database: &Database,
    scope: Option<&str>,
    response: &mut CurlResponse,
    gemini: bool,
) -> Result<(), String> {
    if !(200..300).contains(&response.status) {
        return Ok(());
    }
    let mut collector = Collector::new(gemini);
    if response
        .content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
    {
        collector.push(&response.body, database, scope)?;
        return Ok(());
    }
    // Binary/image replies have no tool state. JSON validity is owned by the
    // existing response validator; malformed completions still fail there.
    if !response.content_type.to_ascii_lowercase().contains("json") {
        return Ok(());
    }
    let Ok(mut parsed) = Json::parse(&response.body) else {
        return Ok(());
    };
    collector.json(&parsed);
    let native = if parsed.get("response").is_some() {
        parsed.get_mut("response").expect("response envelope")
    } else {
        &mut parsed
    };
    if let Some(Json::Array(candidates)) = native.get_mut("candidates") {
        let mut choices = Vec::new();
        for (index, candidate) in candidates.iter_mut().enumerate() {
            let Some(Json::Array(parts)) = candidate
                .get_mut("content")
                .and_then(|c| c.get_mut("parts"))
            else {
                continue;
            };
            let mut calls = Vec::new();
            for part in parts {
                let signature = part.get("thoughtSignature").cloned();
                let Some(Json::Object(function)) = part.get_mut("functionCall") else {
                    continue;
                };
                let id = function
                    .entry("id".into())
                    .or_insert_with(|| Json::string(unique_call_id()))
                    .clone();
                let mut call = object([("id", id)]);
                // A signature we cannot read is not one. Leaving the slot
                // unsigned costs the next turn its exact trace, which the
                // transfer marker covers; refusing costs this completion.
                if let Some(raw) = signature {
                    match raw.as_str().filter(|value| !value.is_empty()) {
                        Some(signature) => set_signature(&mut call, signature)?,
                        None => eprintln!("native Gemini signature unreadable; slot left unsigned"),
                    }
                }
                calls.push(call);
            }
            choices.push(object([
                ("index", Json::number(index as u64)),
                ("message", object([("tool_calls", Json::Array(calls))])),
            ]));
        }
        collector.json(&object([("choices", Json::Array(choices))]));
        response.body = parsed.encode().into_bytes();
    }
    collector.persist(database, scope)
}
