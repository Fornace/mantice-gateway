//! Validate options for the OpenAI Images API.
use crate::*;

mod contract;
mod size;
#[cfg(test)]
mod tests;
pub(crate) use contract::catalog_fields as openai_image_catalog;

pub(crate) struct ImageOptions<'a> {
    pub(crate) prompt: &'a str,
    pub(crate) references: Vec<&'a str>,
    pub(crate) fields: BTreeMap<String, Json>,
    /// Edit mask for the first reference. OpenAI documents it as prompt-based
    /// guidance: pixels outside it are not promised to stay identical.
    pub(crate) mask: Option<&'a str>,
}

pub(crate) fn validate<'a>(
    shape: ClientShape,
    model: &str,
    body: &'a Json,
) -> Result<ImageOptions<'a>, String> {
    if !matches!(shape, ClientShape::ImageGeneration | ClientShape::ImageEdit) {
        return Err("OpenAI image adapter supports image requests only".into());
    }
    let spec = contract::model_spec(model)
        .ok_or_else(|| format!("unsupported OpenAI image model {model}"))?;
    let mut allowed = contract::PARAMETERS.to_vec();
    if !spec.fidelities.is_empty() {
        allowed.push("input_fidelity");
    }
    if !spec.complexities.is_empty() {
        allowed.push("complexity");
    }
    allowed.push("mask");
    reject_image_fields(body, model, &allowed)?;
    let prompt = string(body, "prompt")?.ok_or("image request requires a prompt")?;
    if prompt.trim().is_empty() || prompt.chars().count() > contract::MAX_PROMPT_CHARS {
        return Err(format!(
            "image prompt must contain 1..={} characters",
            contract::MAX_PROMPT_CHARS
        ));
    }
    let references = references(body)?;
    if references.len() > contract::MAX_INPUT_IMAGES {
        return Err(format!(
            "OpenAI images support at most {} references",
            contract::MAX_INPUT_IMAGES
        ));
    }
    if shape == ClientShape::ImageEdit && references.is_empty() {
        return Err("image edit requires a reference image".into());
    }
    let mask = mask_reference(body)?;
    if mask.is_some() && shape != ClientShape::ImageEdit {
        return Err("mask requires an image edit; it applies to the first reference image".into());
    }
    if shape == ClientShape::ImageGeneration && !references.is_empty() {
        return Err(
            "native OpenAI image generation cannot accept references; use image edit".into(),
        );
    }
    enumeration(body, "response_format", contract::RESPONSE_FORMATS)?;
    let mut fields = BTreeMap::new();
    if let Some(value) = string(body, "quality")? {
        if !spec.qualities().contains(&value) {
            return Err(format!(
                "quality must be one of {}",
                spec.qualities().join(", ")
            ));
        }
        fields.insert("quality".into(), Json::string(value));
    }
    for (key, values) in [
        ("background", contract::BACKGROUNDS),
        ("output_format", contract::OUTPUT_FORMATS),
        ("moderation", contract::MODERATIONS),
        ("input_fidelity", spec.fidelities),
        ("complexity", spec.complexities),
    ] {
        if let Some(value) = enumeration(body, key, values)? {
            if key == "input_fidelity" && references.is_empty() {
                return Err("input_fidelity requires an input image".into());
            }
            fields.insert(key.into(), Json::string(value));
        }
    }
    let format = fields
        .get("output_format")
        .and_then(Json::as_str)
        .unwrap_or(contract::DEFAULT_FORMAT);
    if fields.get("background").and_then(Json::as_str) == Some("transparent")
        && !contract::TRANSPARENT_FORMATS.contains(&format)
    {
        return Err("transparent background requires png or webp output_format".into());
    }
    if let Some(value) = integer(body, "output_compression", 0, contract::MAX_COMPRESSION)? {
        if !contract::COMPRESSED_FORMATS.contains(&format) {
            return Err("output_compression requires jpeg or webp output_format".into());
        }
        fields.insert("output_compression".into(), Json::number(value));
    }
    if let Some(value) = integer(body, "n", 1, contract::MAX_N)? {
        fields.insert("n".into(), Json::number(value));
    }
    if let Some(value) = integer(body, "partial_images", 0, contract::MAX_PARTIAL_IMAGES)? {
        if value > 0 {
            return Err("native OpenAI partial_images > 0 requires streaming, which this image endpoint does not support".into());
        }
        fields.insert("partial_images".into(), Json::number(value));
    }
    if let Some(value) = size::resolve(body, spec.arbitrary_size)? {
        fields.insert("size".into(), Json::string(value));
    }
    Ok(ImageOptions {
        prompt,
        references,
        fields,
        mask,
    })
}

fn references(body: &Json) -> Result<Vec<&str>, String> {
    let Some(value) = body.get("image_urls") else {
        return Ok(Vec::new());
    };
    let values = value.as_array().ok_or("image_urls must be an array")?;
    values
        .iter()
        .map(|value| {
            let url = value
                .as_str()
                .filter(|url| !url.trim().is_empty())
                .ok_or("image_urls must contain non-empty strings")?;
            image_url(url)
        })
        .collect()
}

/// Accept the canonical string form and OpenAI's `{"image_url": ...}` object.
fn mask_reference(body: &Json) -> Result<Option<&str>, String> {
    let Some(value) = body.get("mask") else {
        return Ok(None);
    };
    let url = match value.as_object() {
        Some(fields) => {
            if fields.len() != 1 || !fields.contains_key("image_url") {
                return Err(
                    "mask supports image_url only; file_id requires provider file upload support"
                        .into(),
                );
            }
            fields.get("image_url").and_then(Json::as_str)
        }
        None => value.as_str(),
    }
    .filter(|url| !url.trim().is_empty())
    .ok_or("mask must be an image URL, data URL or {\"image_url\": ...}")?;
    image_url(url).map(Some)
}

fn image_url(url: &str) -> Result<&str, String> {
    if url.len() > contract::MAX_IMAGE_URL_BYTES {
        return Err("image_url exceeds OpenAI's 20971520 byte limit".into());
    }
    if !url.starts_with("https://")
        && !url.starts_with("http://")
        && !url.starts_with("data:image/")
    {
        return Err("image_url must be an HTTP URL or image data URL".into());
    }
    Ok(url)
}

pub(super) fn string<'a>(body: &'a Json, key: &str) -> Result<Option<&'a str>, String> {
    body.get(key)
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| format!("{key} must be a string"))
        })
        .transpose()
}

fn enumeration<'a>(body: &'a Json, key: &str, values: &[&str]) -> Result<Option<&'a str>, String> {
    let value = string(body, key)?;
    if let Some(value) = value
        && !values.contains(&value)
    {
        return Err(format!("{key} must be one of {}", values.join(", ")));
    }
    Ok(value)
}

fn integer(body: &Json, key: &str, min: u64, max: u64) -> Result<Option<u64>, String> {
    body.get(key)
        .map(|value| {
            let number = value
                .as_u64()
                .ok_or_else(|| format!("{key} must be an integer"))?;
            if !(min..=max).contains(&number) {
                return Err(format!("{key} must be between {min} and {max}"));
            }
            Ok(number)
        })
        .transpose()
}
