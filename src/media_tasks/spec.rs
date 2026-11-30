//! Public route contract for media tasks: video editing and video dubbing.
//!
//! There is no OpenAI endpoint for these operations, so Mantice exposes a
//! single submission path, `POST /v1/media/tasks`, plus a normalized poll
//! path, `GET /v1/media/tasks/{id}`. The submitted JSON carries a media task
//! `kind`; the selected route's upstream decides how fields translate.
use crate::*;
use std::sync::Arc;

pub(crate) const MEDIA_TASKS_PATH: &str = "/v1/media/tasks";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MediaTaskKind {
    /// Edit an existing video from a prompt. Upstream: fal Kling O3 Pro
    /// video-to-video edit.
    VideoEdit,
    /// Dub a video or audio track into another language. Upstream: fal
    /// ElevenLabs Dubbing v2.
    VideoDubbing,
}

impl MediaTaskKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            MediaTaskKind::VideoEdit => "video_edit",
            MediaTaskKind::VideoDubbing => "video_dubbing",
        }
    }
}

pub(crate) fn media_task_kind(value: &str) -> Result<MediaTaskKind, String> {
    match value {
        "video_edit" => Ok(MediaTaskKind::VideoEdit),
        "video_dubbing" => Ok(MediaTaskKind::VideoDubbing),
        other => Err(format!(
            "unknown media task kind {other}; supported kinds are video_edit and video_dubbing"
        )),
    }
}

/// Validate the public request body and return the cleaned body. Errors are
/// returned as client responses because they must not spend an upstream route.
pub(crate) fn validate_request(body: &Json) -> Result<(MediaTaskKind, Json), String> {
    let kind = media_task_kind(
        body.get("kind")
            .and_then(Json::as_str)
            .ok_or_else(|| "media task kind is required".to_string())?,
    )?;
    let mut output = Json::Object(body.as_object().cloned().unwrap_or_default());
    let Json::Object(fields) = &mut output else {
        unreachable!("media task body is an object");
    };
    fields.remove("model");
    match kind {
        MediaTaskKind::VideoEdit => {
            require_prompt(fields)?;
            let video = fields
                .remove("video")
                .or_else(|| fields.remove("video_url"))
                .and_then(|value| value.as_str().map(str::to_string))
                .ok_or_else(|| "media task video is required".to_string())?;
            fields.insert(
                "video_url".to_string(),
                Json::string(media_url_value(&video)?),
            );
            if let Some(images) = fields.remove("image_urls") {
                fields.insert("image_urls".to_string(), media_url_array(images)?);
            }
            if let Some(keep_audio) = fields.get("keep_audio")
                && keep_audio.as_bool().is_none()
            {
                return Err("media task keep_audio must be a boolean".to_string());
            }
        }
        MediaTaskKind::VideoDubbing => {
            let target_lang = fields
                .remove("target_lang")
                .or_else(|| fields.remove("target_language"))
                .and_then(|value| {
                    value
                        .as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                })
                .ok_or_else(|| "media task target_lang is required".to_string())?;
            fields.insert("target_lang".to_string(), Json::string(target_lang));
            if let Some(source_lang) = fields.remove("source_lang") {
                let source_lang = source_lang
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "media task source_lang must be a language code".to_string())?;
                fields.insert("source_lang".to_string(), Json::string(source_lang));
            }
            if let Some(num_speakers) = fields.get("num_speakers") {
                let speakers = num_speakers
                    .as_u64()
                    .filter(|speakers| (1..=50).contains(speakers))
                    .ok_or_else(|| {
                        "media task num_speakers must be between 1 and 50".to_string()
                    })?;
                fields.insert("num_speakers".to_string(), Json::number(speakers));
            }
            let video = fields
                .remove("video")
                .or_else(|| fields.remove("video_url"))
                .and_then(|value| value.as_str().map(str::to_string));
            let audio = fields
                .remove("audio")
                .or_else(|| fields.remove("audio_url"))
                .and_then(|value| value.as_str().map(str::to_string));
            match (video, audio) {
                (Some(video), _) => {
                    fields.insert(
                        "video_url".to_string(),
                        Json::string(media_url_value(&video)?),
                    );
                }
                (None, Some(audio)) => {
                    fields.insert(
                        "audio_url".to_string(),
                        Json::string(media_url_value(&audio)?),
                    );
                }
                (None, None) => {
                    return Err("media task requires video or audio".to_string());
                }
            }
        }
    }
    Ok((kind, output))
}

fn require_prompt(fields: &mut BTreeMap<String, Json>) -> Result<(), String> {
    let prompt = fields
        .get("prompt")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "media task prompt is required".to_string())?;
    fields.insert("prompt".to_string(), Json::string(prompt));
    Ok(())
}

fn media_url_array(value: Json) -> Result<Json, String> {
    let items = value
        .as_array()
        .ok_or_else(|| "media task image_urls must be an array".to_string())?;
    if items.len() > 9 {
        return Err("media task accepts at most 9 reference images".to_string());
    }
    let mut urls = Vec::with_capacity(items.len());
    for item in items {
        let url = item
            .as_str()
            .ok_or_else(|| "media task image_urls entries must be strings".to_string())?;
        urls.push(Json::string(media_url_value(url)?));
    }
    Ok(Json::Array(urls))
}

/// Handle POST /v1/media/tasks: validate the public contract, rewrite the
/// requested model, and run the normal candidate pipeline with
/// `ClientShape::MediaTask`.
pub(crate) fn handle_submission(
    state: &Arc<AppState>,
    request: HttpRequest,
    principal: ApiPrincipal,
) -> HttpResponse {
    let parsed = match Json::parse(&request.body) {
        Ok(parsed) => parsed,
        Err(error) => return HttpResponse::error(400, format!("invalid JSON: {error}")),
    };
    let requested_model = parsed
        .get("model")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("openai/default");
    if let Some(token_hash) = principal.token_hash()
        && !token_allows_model(state, token_hash, requested_model)
    {
        return HttpResponse::error(403, format!("model {requested_model} is not allowed"));
    }
    let (kind, upstream_body) = match validate_request(&parsed) {
        Ok(result) => result,
        Err(error) => return HttpResponse::error(400, error),
    };
    let Json::Object(mut fields) = upstream_body else {
        return HttpResponse::error(400, "media task body must be an object");
    };
    fields.insert("model".to_string(), Json::string(requested_model));
    fields.insert("media_task_kind".to_string(), Json::string(kind.as_str()));
    let mut request = request;
    request.body = Json::Object(fields).encode().into_bytes();
    inference::handle_inner(state, request, MEDIA_TASKS_PATH, principal, None)
}
