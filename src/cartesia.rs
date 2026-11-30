use crate::*;

pub(crate) fn prepare(
    config: &ProviderConfig,
    voice: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let transcript = body
        .get("input")
        .and_then(Json::as_str)
        .ok_or_else(|| "audio speech input is required".to_string())?;
    let model_id = body
        .get("model_id")
        .and_then(Json::as_str)
        .unwrap_or("sonic-3.6");
    let container = match body.get("response_format").and_then(Json::as_str) {
        Some("wav") | Some("pcm") => "wav",
        _ => "mp3",
    };
    let mut output_format = Json::object();
    output_format.insert("container".to_string(), Json::string(container));
    output_format.insert("sample_rate".to_string(), Json::number(44_100));
    output_format.insert("sample_size".to_string(), Json::number(16));
    if container == "wav" {
        output_format.insert("encoding".to_string(), Json::string("pcm_s16le"));
    }
    let output = object([
        ("model_id", Json::string(model_id)),
        ("transcript", Json::string(transcript)),
        (
            "voice",
            body.get("voice")
                .cloned()
                .unwrap_or_else(|| Json::string(voice)),
        ),
        ("output_format", Json::Object(output_format)),
    ]);
    let base_url = resolved_provider_base_url(config)?;
    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Accept".to_string(), format!("audio/{container}")),
        ("Cartesia-Version".to_string(), "2026-08-14".to_string()),
    ];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!("{}/tts/bytes", base_url.trim_end_matches('/')),
        method: "POST".to_string(),
        headers,
        body: output.encode().into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "audio".to_string(),
        adapter: None,
    })
}
