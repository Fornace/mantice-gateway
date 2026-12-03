//! fal media endpoint preparation.
//!
//! Three public routes reach fal with shapes the generic OpenAI-compatible
//! path cannot express:
//!
//! - `image-edit` (POST /v1/images/edits): synchronous Muse edit at
//!   `https://fal.run/meta/muse-image/edit`.
//! - `transcription` (POST /v1/audio/transcriptions): synchronous
//!   ElevenLabs Scribe at `https://fal.run/fal-ai/elevenlabs/speech-to-text`.
//! - `video-edit` and `video-dubbing` (POST /v1/media/tasks):
//!   queue submission through the provider's `queue.fal.run` base URL.
//!
//! The synchronous endpoints keep the OpenAI client contract: the caller
//! uploads multipart media, the gateway replies with the final media result.
//! The media-task endpoints queue and return a normalized task handle.
use crate::*;

const FAL_SYNC_HOST: &str = "https://fal.run";

pub(crate) fn prepare_fal_sync(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let upstream = match shape {
        ClientShape::ImageEdit if model == IDEOGRAM_EDIT_MODEL => ideogram_image_edit(body)?,
        ClientShape::ImageEdit if model == "meta/muse-image/edit" => fal_image_edit(body)?,
        ClientShape::ImageEdit if model == SEEDREAM_EDIT_MODEL => seedream_image_edit(body)?,
        ClientShape::ImageEdit if model == FLUX3_EDIT_MODEL => flux3_image_edit(body)?,
        ClientShape::ImageEdit => {
            return Err(format!("fal image model {model} has no option mapping"));
        }
        ClientShape::AudioTranscription => fal_transcription(body)?,
        _ => {
            return Err(format!(
                "provider kind fal does not support client shape {shape:?}"
            ));
        }
    };
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    apply_provider_auth(config, &mut headers)?;
    let delivery = match model {
        IDEOGRAM_EDIT_MODEL => "fal-ideogram",
        SEEDREAM_EDIT_MODEL => "fal-seedream",
        FLUX3_EDIT_MODEL => "fal-flux3",
        _ => "fal-media",
    };
    Ok(PreparedRequest {
        url: format!("{FAL_SYNC_HOST}/{model}"),
        method: "POST".to_string(),
        headers,
        body: upstream.encode().into_bytes(),
        direct: false,
        legacy_completion_chat_adapter: false,
        provider_shape: if shape == ClientShape::ImageEdit && delivery != "fal-media" {
            // b64_json is a gateway delivery choice: the provider returns URLs
            // and the shared normalizer downloads them to native bytes.
            if body.get("response_format").and_then(Json::as_str) == Some("b64_json") {
                format!("{delivery}-b64")
            } else {
                format!("{delivery}-url")
            }
        } else {
            delivery.to_string()
        },
        adapter: None,
    })
}

pub(crate) fn prepare_fal_media_task(
    config: &ProviderConfig,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let base_url = resolved_provider_base_url(config)?;
    let mut upstream = match model {
        "fal-ai/kling-video/o3/pro/video-to-video/edit" => body.clone(),
        "fal-ai/elevenlabs/dubbing" => body.clone(),
        other => {
            return Err(format!(
                "media task route {other} has no fal queue translation"
            ));
        }
    };
    strip_gateway_fields(&mut upstream);
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!("{}/{model}", base_url.trim_end_matches('/')),
        method: "POST".to_string(),
        headers,
        body: upstream.encode().into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "openai".to_string(),
        adapter: None,
    })
}

/// Remove gateway-internal fields before the body is forwarded upstream.
/// Caller-facing fields keep passing through so future upstream options
/// (elements, shot_type, highest_resolution, ...) stay usable without a
/// gateway change.
fn strip_gateway_fields(value: &mut Json) {
    if let Json::Object(map) = value {
        map.remove("model");
        map.remove("media_task_kind");
    }
}

fn fal_image_edit(body: &Json) -> Result<Json, String> {
    reject_image_fields(
        body,
        "meta/muse-image/edit",
        &[
            "n",
            "num_images",
            "aspect_ratio",
            "output_format",
            "sync_mode",
            "response_format",
        ],
    )?;
    let prompt = body
        .get("prompt")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "image edit prompt is required".to_string())?;
    let mut fields = BTreeMap::new();
    fields.insert("prompt".to_string(), Json::string(prompt));
    let urls = body
        .get("image_urls")
        .and_then(Json::as_array)
        .ok_or_else(|| "image edit requires at least one image".to_string())?;
    if !(1..=10).contains(&urls.len()) {
        return Err("Muse edit requires between 1 and 10 reference images".to_string());
    }
    let mut images = Vec::with_capacity(urls.len());
    for url in urls {
        let url = url
            .as_str()
            .ok_or_else(|| "image_urls entries must be strings".to_string())?;
        images.push(Json::string(media_url_value(url)?));
    }
    fields.insert("image_urls".to_string(), Json::Array(images));
    if let Some(format) = body.get("output_format") {
        let format = format
            .as_str()
            .filter(|v| matches!(*v, "jpeg" | "png" | "webp"))
            .ok_or("Muse output_format must be jpeg, png or webp")?;
        fields.insert("output_format".to_string(), Json::string(format));
    }
    if let Some(ratio) = body.get("aspect_ratio") {
        let ratio = ratio.as_str().ok_or("Muse aspect_ratio must be a string")?;
        let (width, height) = ratio
            .split_once(':')
            .ok_or("Muse aspect_ratio must be W:H")?;
        let width = width
            .parse::<u64>()
            .map_err(|_| "invalid Muse aspect width")?;
        let height = height
            .parse::<u64>()
            .map_err(|_| "invalid Muse aspect height")?;
        if width == 0 || height == 0 || width.max(height) > height.min(width).saturating_mul(16) {
            return Err("Muse aspect_ratio must be between 1:16 and 16:1".into());
        }
        fields.insert("aspect_ratio".to_string(), Json::string(ratio));
    }
    if body.get("n").is_some() && body.get("num_images").is_some() {
        return Err("Muse n and num_images conflict".into());
    }
    if let Some(number) = body.get("num_images").or_else(|| body.get("n")) {
        let number = number
            .as_u64()
            .ok_or("Muse image count must be an integer")?;
        if !(1..=10).contains(&number) {
            return Err("image edit num_images must be between 1 and 10".to_string());
        }
        fields.insert("num_images".to_string(), Json::number(number));
    }
    if let Some(sync) = body.get("sync_mode") {
        fields.insert(
            "sync_mode".into(),
            Json::Bool(sync.as_bool().ok_or("Muse sync_mode must be boolean")?),
        );
    }
    if body
        .get("response_format")
        .is_some_and(|value| value.as_str() != Some("url"))
    {
        return Err(
            "Muse response_format supports url only; use sync_mode for inline output".into(),
        );
    }
    Ok(Json::Object(fields))
}

fn fal_transcription(body: &Json) -> Result<Json, String> {
    let audio_url = body
        .get("media_url")
        .and_then(Json::as_str)
        .ok_or_else(|| "transcription file is required".to_string())?;
    let mut fields = BTreeMap::new();
    fields.insert(
        "audio_url".to_string(),
        Json::string(media_url_value(audio_url)?),
    );
    if let Some(language) = body.get("language") {
        let code = language
            .as_str()
            .map(|value| value.to_ascii_lowercase())
            .or_else(|| {
                language
                    .get("language_code")
                    .and_then(Json::as_str)
                    .map(|value| value.to_ascii_lowercase())
            });
        if let Some(code) = code
            && code.len() == 2
        {
            fields.insert("language_code".to_string(), Json::string(code));
        }
    }
    if let Some(diarize) = body.get("diarize").and_then(Json::as_bool) {
        fields.insert("diarize".to_string(), Json::Bool(diarize));
    }
    if let Some(tag) = body.get("tag_audio_events").and_then(Json::as_bool) {
        fields.insert("tag_audio_events".to_string(), Json::Bool(tag));
    }
    Ok(Json::Object(fields))
}
