//! Durable production normalization bindings for native provider responses.
use super::*;

pub(super) fn adapter_definition(config: &ProviderConfig, model: &str) -> Json {
    config
        .adapters
        .get(model)
        .or_else(|| {
            let basename = model_basename(model);
            config
                .adapters
                .iter()
                .find_map(|(key, value)| (model_basename(key) == basename).then_some(value))
        })
        .cloned()
        .unwrap_or(Json::Null)
}

pub(super) fn prepared(line: &Json, job: &store::Job) -> BatchResult<PreparedRequest> {
    let provider_shape = line
        .get("provider_shape")
        .and_then(Json::as_str)
        .or_else(|| job.meta.get("provider_kind").and_then(Json::as_str))
        .ok_or("native provider response shape missing")?;
    let definition = line
        .get("adapter_definition")
        .filter(|value| **value != Json::Null);
    let mut adapter = provider_adapters::compile(definition)?;
    if line.get("gemini_reasoning_adapter").and_then(Json::as_bool) == Some(true) {
        adapter = provider_adapters::with_gemini_reasoning(adapter)?;
    }
    Ok(PreparedRequest {
        url: line
            .get("prepared_url")
            .and_then(Json::as_str)
            .unwrap_or("")
            .into(),
        method: "POST".into(),
        headers: Vec::new(),
        body: line
            .get("wire")
            .ok_or("native wire missing")?
            .encode()
            .into_bytes(),
        direct: line.get("direct").and_then(Json::as_bool).unwrap_or(false),
        legacy_completion_chat_adapter: line
            .get("legacy_completion_chat_adapter")
            .and_then(Json::as_bool)
            .unwrap_or(false),
        provider_shape: provider_shape.into(),
        adapter: Some(adapter),
    })
}
