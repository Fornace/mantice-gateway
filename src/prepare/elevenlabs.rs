use crate::*;

pub(crate) fn prepare_elevenlabs(
    config: &ProviderConfig,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let base_url = resolved_provider_base_url(config)?;
    let voice = body.get("voice").and_then(Json::as_str).unwrap_or(model);
    let text = body
        .get("input")
        .and_then(Json::as_str)
        .ok_or_else(|| "audio speech input is required".to_string())?;
    let model_id = body
        .get("model_id")
        .and_then(Json::as_str)
        .unwrap_or("eleven_multilingual_v2");
    let output = object([
        ("text", Json::string(text)),
        ("model_id", Json::string(model_id)),
    ]);
    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Accept".to_string(), "audio/mpeg".to_string()),
    ];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!(
            "{}/v1/text-to-speech/{}",
            base_url.trim_end_matches('/'),
            url_encode(voice)
        ),
        method: "POST".to_string(),
        headers,
        body: output.encode().into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "audio".to_string(),
        adapter: None,
    })
}
