use super::*;

pub(super) const PARAMETERS: &[&str] = &[
    "prompt",
    "n",
    "size",
    "aspect_ratio",
    "background",
    "thinking",
    "extra_body",
    "image_urls",
    "output_format",
    "response_format",
    "max_output_tokens",
    "max_input_tokens",
];

pub(super) fn generation_config(model: contract::Model, body: &Json) -> Result<Json, String> {
    if let Some(n) = body.get("n")
        && n.as_u64() != Some(1)
    {
        return Err(
            "Gemini images support only integer n=1 (requested image count is not guaranteed)"
                .into(),
        );
    }
    if let Some(format) = body.get("response_format")
        && format.as_str() != Some("b64_json")
    {
        return Err("Gemini Images API response_format supports only b64_json".into());
    }
    let mut generation = Json::object();
    if body.get("max_output_tokens").is_some() || body.get("max_input_tokens").is_some() {
        if model != contract::Model::NanoBanana21 {
            return Err(
                "explicit image token budgets are documented only for gemini-nano-banana-2.1"
                    .into(),
            );
        }
        if let Some(limit) = body.get("max_output_tokens") {
            let limit = limit
                .as_u64()
                .filter(|n| (1..=32768).contains(n))
                .ok_or("max_output_tokens must be an integer from 1 to 32768")?;
            generation.insert("maxOutputTokens".into(), Json::number(limit));
            generation.insert("candidateCount".into(), Json::number(1));
        }
        if let Some(limit) = body.get("max_input_tokens") {
            limit
                .as_u64()
                .filter(|n| (1..=131072).contains(n))
                .ok_or("max_input_tokens must be an integer from 1 to 131072")?;
        }
    }
    generation.insert(
        "responseModalities".into(),
        Json::Array(vec![Json::string("TEXT"), Json::string("IMAGE")]),
    );
    if let Some(thinking) = thinking::config(model, body)? {
        generation.insert("thinkingConfig".into(), thinking);
    }
    if let Some(image) = image_config(model, body)? {
        generation.insert("imageConfig".into(), image);
    }
    if let Some(format) = body.get("output_format") {
        let format = format
            .as_str()
            .ok_or("Gemini image output_format must be a string")?;
        if !model.output_formats().contains(&format) {
            return Err(format!(
                "Gemini image output_format supports only documented {} encoding",
                model.output_formats().join(" or ")
            ));
        }
        if format == "jpeg"
            && body
                .get("background")
                .and_then(Json::as_str)
                .is_some_and(|bg| bg.eq_ignore_ascii_case("transparent"))
        {
            return Err(
                "Gemini transparent background cannot be combined with jpeg output_format".into(),
            );
        }
        let mime = match format {
            "jpeg" => "IMAGE_JPEG",
            "png" => "IMAGE_PNG",
            _ => unreachable!(),
        };
        // The native API documents ImageResponseFormat.MimeType. ImageConfig
        // has no encoding/compression fields; responseMimeType is for text.
        generation.insert(
            "responseFormat".into(),
            object([("image", object([("mimeType", Json::string(mime))]))]),
        );
    }
    Ok(Json::Object(generation))
}

fn image_config(model: contract::Model, body: &Json) -> Result<Option<Json>, String> {
    let mut image = Json::object();
    if let Some(background) = body.get("background") {
        if !model.supports_background() {
            return Err(
                "Gemini background transparency is documented only for gemini-nano-banana-3".into(),
            );
        }
        let background = background
            .as_str()
            .ok_or("Gemini background must be a string")?;
        let mapped = match background.to_ascii_lowercase().as_str() {
            "auto" => "AUTO",
            "transparent" => "TRANSPARENT",
            "opaque" => "OPAQUE",
            _ => return Err(format!("unsupported Gemini model background: {background}")),
        };
        image.insert("background".into(), Json::string(mapped));
    }
    if let Some(aspect) = body.get("aspect_ratio") {
        let aspect = aspect
            .as_str()
            .ok_or("Gemini aspect_ratio must be a string")?;
        if !model.supports_ratio(aspect) {
            return Err(format!("unsupported Gemini model aspect_ratio: {aspect}"));
        }
        image.insert("aspectRatio".into(), Json::string(aspect));
    }
    if let Some(size) = body.get("size") {
        let size = size.as_str().ok_or("Gemini size must be a string")?;
        if model.sizes().contains(&size) {
            image.insert("imageSize".into(), Json::string(size));
        } else if size != "auto" {
            let (aspect, tier) = model.dimensions(size).ok_or_else(|| {
                format!(
                    "unsupported Gemini model size {size}; use {} or exact documented dimensions",
                    model.sizes().join(", ")
                )
            })?;
            if let Some(explicit) = image.get("aspectRatio")
                && explicit.as_str() != Some(aspect)
            {
                return Err(format!("Gemini size {size} conflicts with aspect_ratio"));
            }
            image.insert("aspectRatio".into(), Json::string(aspect));
            image.insert("imageSize".into(), Json::string(tier));
        }
    }
    Ok((!image.is_empty()).then_some(Json::Object(image)))
}
