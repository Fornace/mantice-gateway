//! Normalize fal media results into the public OpenAI-style contracts.
//!
//! - fal image edits (Muse, Seedream) -> `{created, data:[{url}]}`.
//! - ElevenLabs Scribe -> `{text, language, language_probability, words}`.
use crate::*;

pub(crate) fn image_edit(result: &Json) -> Result<Json, String> {
    let images = result
        .get("images")
        .and_then(Json::as_array)
        .ok_or_else(|| "fal image edit result has no images".to_string())?;
    if images.is_empty() {
        return Err("fal image edit returned no images".to_string());
    }
    let mut data = Vec::with_capacity(images.len());
    for image in images {
        let url = image
            .get("url")
            .and_then(Json::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "fal image edit image has no url".to_string())?;
        let mut fields = image
            .as_object()
            .ok_or("fal image edit image must be an object")?
            .clone();
        fields.insert("url".into(), Json::string(url));
        data.push(Json::Object(fields));
    }
    let mut fields = result
        .as_object()
        .ok_or("fal image edit result must be an object")?
        .clone();
    fields.remove("images");
    fields.insert("created".into(), Json::number(unix_seconds()));
    fields.insert("data".into(), Json::Array(data));
    Ok(Json::Object(fields))
}

pub(crate) fn transcription(result: &Json) -> Result<Json, String> {
    let text = result
        .get("text")
        .and_then(Json::as_str)
        .ok_or_else(|| "transcription result has no text".to_string())?;
    let mut fields = vec![
        ("text", Json::string(text)),
        (
            "language",
            result
                .get("language_code")
                .and_then(Json::as_str)
                .map(Json::string)
                .unwrap_or_else(|| Json::string("en")),
        ),
    ];
    if let Some(probability) = result.get("language_probability") {
        fields.push(("language_probability", probability.clone()));
    }
    if let Some(words) = result.get("words") {
        fields.push(("words", words.clone()));
    }
    Ok(object(fields))
}
