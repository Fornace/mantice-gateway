//! Native generateContent image requests and Images API replies.
//! Model contracts: artifacts/image-options/2026-10-11/gemini/contract.md.
use crate::*;

pub(crate) mod budget;
mod catalog;
mod contract;
mod failure;
mod options;
mod references;
mod response;
mod thinking;

pub(crate) use catalog::catalog_fields;
pub(crate) use response::{failed_response, openai_response};

pub(crate) fn prepare(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let contract = contract::Model::for_id(model)?;
    let mut allowed = options::PARAMETERS.to_vec();
    allowed.extend(["reasoning_effort", "model_card", "routing_metadata"]);
    reject_image_fields(body, model, &allowed)?;
    let generation = options::generation_config(contract, body)?;
    let prompt = body
        .get("prompt")
        .and_then(Json::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "image prompt is required".to_string())?;
    let parts = references::image_parts(shape, prompt, body)?;
    let output = object([
        (
            "contents",
            Json::Array(vec![object([
                ("role", Json::string("user")),
                ("parts", Json::Array(parts)),
            ])]),
        ),
        ("generationConfig", generation),
    ]);
    let base_url = resolved_provider_base_url(config)?;
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!(
            "{}/v1beta/models/{}:generateContent",
            base_url.trim_end_matches('/'),
            url_encode(model)
        ),
        method: "POST".to_string(),
        headers,
        body: output.encode().into_bytes(),
        direct: false,
        legacy_completion_chat_adapter: false,
        provider_shape: "gemini-image".to_string(),
        adapter: None,
    })
}
