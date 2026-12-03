//! Multipart to fal JSON translation for OpenAI media endpoints.
//!
//! OpenAI-style image edits and audio transcriptions arrive as multipart
//! uploads. fal media endpoints expect a JSON body with a media URL, so the
//! gateway parses the upload, embeds it as a data URL, and hands a JSON body
//! to the normal candidate preparation path.
use crate::*;

/// Translate a multipart media request into a JSON body.
pub fn prepare_media_multipart(
    body: &[u8],
    content_type: &str,
    ideogram: bool,
) -> Result<Json, String> {
    let parts = parse_multipart(body, content_type)?;
    if ideogram {
        return ideogram_multipart(&parts);
    }
    let mut fields = BTreeMap::new();
    let mut image_urls = Vec::new();
    for part in &parts {
        if part.filename.is_some() {
            let content_type = media_content_type(part);
            let url = Json::string(data_url(&content_type, &part.data)?);
            match part.name.as_str() {
                "image" | "image[]" | "images" | "images[]" => image_urls.push(url),
                "mask" => {
                    if fields.insert("mask".to_string(), url).is_some() {
                        return Err("multipart mask must occur once".into());
                    }
                }
                "file" => {
                    if fields.insert("media_url".to_string(), url).is_some() {
                        return Err("multipart file must occur once".into());
                    }
                    if let Some(filename) = part.filename.clone() {
                        fields.insert("filename".to_string(), Json::string(filename));
                    }
                }
                name => return Err(format!("unsupported multipart file field {name}")),
            }
            continue;
        }
        let value = std::str::from_utf8(&part.data)
            .map_err(|_| format!("multipart field {} must be UTF-8", part.name))?;
        let value = if part.name == "prompt" {
            value
        } else {
            value.trim()
        };
        if value.is_empty() {
            continue;
        }
        match part.name.as_str() {
            "model" => {}
            "image" | "image[]" | "images" | "images[]" | "image_url" => {
                image_urls.push(Json::string(media_url_value(value)?));
            }
            "image_urls" => {
                if value.starts_with('[') {
                    let urls = Json::parse(value.as_bytes())?;
                    for item in urls.as_array().ok_or("image_urls must be an array")? {
                        image_urls.push(Json::string(media_url_value(
                            item.as_str().ok_or("image_urls entries must be strings")?,
                        )?));
                    }
                } else {
                    for item in value.split(',') {
                        image_urls.push(Json::string(media_url_value(item)?));
                    }
                }
            }
            name => {
                let parsed = if matches!(
                    name,
                    "prompt"
                        | "user"
                        | "size"
                        | "resolution"
                        | "version"
                        | "quality"
                        | "aspect"
                        | "aspect_ratio"
                        | "reference_detail"
                        | "output_format"
                        | "output_compression_format"
                        | "background"
                        | "response_format"
                        | "action"
                        | "moderation"
                        | "reasoning_effort"
                        | "input_fidelity"
                ) {
                    Json::string(value)
                } else if value.starts_with('{') || value.starts_with('[') {
                    Json::parse(value.as_bytes())?
                } else if value == "true" || value == "false" {
                    Json::Bool(value == "true")
                } else if value == "null" {
                    Json::Null
                } else {
                    optional_json_number(value).unwrap_or_else(|| Json::string(value))
                };
                if fields.insert(name.to_string(), parsed).is_some() {
                    return Err(format!("multipart field {name} must occur once"));
                }
            }
        }
    }
    if !image_urls.is_empty() {
        fields.insert("image_urls".to_string(), Json::Array(image_urls));
    }
    Ok(Json::Object(fields))
}

/// Ideogram keeps the public field types and repeated image order exactly.
fn ideogram_multipart(parts: &[crate::multipart::MultipartPart]) -> Result<Json, String> {
    let mut fields = BTreeMap::new();
    let mut images = Vec::new();
    for part in parts {
        let name = part.name.as_str();
        if !matches!(
            name,
            "model"
                | "prompt"
                | "image"
                | "image[]"
                | "n"
                | "size"
                | "quality"
                | "seed"
                | "response_format"
                | "edit_precision"
                | "sync_mode"
                | "image_size"
                | "num_images"
                | "mask"
        ) {
            return Err(format!(
                "Ideogram edit does not support multipart field {name}"
            ));
        }
        if part.filename.is_some() {
            if !matches!(name, "image" | "image[]" | "mask") {
                return Err(format!("Ideogram {name} must be a text field"));
            }
            let normalized = super::jpeg_container::jpeg_primary(&part.data)?;
            let mime = if normalized.starts_with(b"\xff\xd8") {
                "image/jpeg".into()
            } else {
                media_content_type(part)
            };
            let url = Json::string(data_url(&mime, &normalized)?);
            if name == "mask" {
                if fields.insert("mask".into(), url).is_some() {
                    return Err("Ideogram multipart mask must occur once".into());
                }
            } else {
                images.push(url);
            }
        } else {
            let value = std::str::from_utf8(&part.data)
                .map_err(|_| format!("Ideogram {name} must be UTF-8"))?;
            if matches!(name, "image" | "image[]") {
                images.push(Json::string(media_url_value(value)?));
            } else if name == "mask" {
                if fields
                    .insert("mask".into(), Json::string(media_url_value(value)?))
                    .is_some()
                {
                    return Err("Ideogram multipart mask must occur once".into());
                }
            } else {
                let value = if matches!(name, "n" | "num_images" | "seed") {
                    optional_json_number(value.trim())
                        .ok_or_else(|| format!("Ideogram {name} must be an integer"))?
                } else if name == "sync_mode" {
                    match value.trim() {
                        "true" => Json::Bool(true),
                        "false" => Json::Bool(false),
                        _ => return Err("Ideogram sync_mode must be boolean".into()),
                    }
                } else if name == "image_size" && value.trim().starts_with('{') {
                    Json::parse(value.trim().as_bytes())?
                } else {
                    Json::string(if name == "prompt" {
                        value
                    } else {
                        value.trim()
                    })
                };
                if fields.insert(name.to_string(), value).is_some() {
                    return Err(format!("Ideogram multipart field {name} must occur once"));
                }
            }
        }
    }
    fields.insert("image_urls".into(), Json::Array(images));
    Ok(Json::Object(fields))
}
