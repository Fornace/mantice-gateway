//! Shared admission mechanics for model-owned image option contracts.
use crate::*;

pub(crate) fn normalize_image_references(body: &mut Json) -> Result<(), String> {
    let Json::Object(fields) = body else {
        return Err("image edit body must be an object".into());
    };
    if fields.contains_key("images") && fields.contains_key("image_urls") {
        return Err("images and image_urls conflict".into());
    }
    if let Some(images) = fields.remove("images") {
        let images = images.as_array().ok_or("images must be an array")?;
        let urls = images.iter().map(|image| {
            let fields = image.as_object().ok_or("images entries must contain image_url")?;
            if fields.len() != 1 || !fields.contains_key("image_url") {
                return Err("image references support image_url only; file_id requires provider file upload support".into());
            }
            let url = fields["image_url"].as_str().ok_or("image_url must be a string")?;
            media_url_value(url).map(Json::string)
        }).collect::<Result<Vec<_>, String>>()?;
        fields.insert("image_urls".into(), Json::Array(urls));
    }
    Ok(())
}

pub(crate) fn explicit_image_thinking(body: &Json) -> bool {
    body.get("reasoning_effort").is_some()
        || body
            .get("thinking")
            .or_else(|| google_thinking_config(body))
            .is_some_and(|value| {
                value.get("thinkingLevel").is_some() || value.get("thinking_level").is_some()
            })
}

pub(crate) fn merge_image_thinking_default(
    output: &mut BTreeMap<String, Json>,
    body: &Json,
    key: &str,
    value: &Json,
) -> Result<bool, String> {
    if key != "thinking" || body.get("thinking").is_none() {
        return Ok(false);
    }
    let source = value
        .as_object()
        .ok_or("deployed image thinking must be an object")?;
    let target = output.get_mut("thinking").ok_or("image thinking missing")?;
    let Json::Object(target) = target else {
        return Err("image thinking must be an object".into());
    };
    for (field, default) in source {
        let alias = match field.as_str() {
            "thinkingLevel" => "thinking_level",
            "thinking_level" => "thinkingLevel",
            "includeThoughts" => "include_thoughts",
            "include_thoughts" => "includeThoughts",
            _ => field.as_str(),
        };
        if !target.contains_key(field)
            && !target.contains_key(alias)
            && !(explicit_image_thinking(body)
                && matches!(field.as_str(), "thinkingLevel" | "thinking_level"))
        {
            target.insert(field.clone(), default.clone());
        }
    }
    Ok(true)
}

pub fn reject_image_fields(body: &Json, model: &str, allowed: &[&str]) -> Result<(), String> {
    let fields = body
        .as_object()
        .ok_or("image request body must be an object")?;
    for key in fields.keys() {
        if !matches!(
            key.as_str(),
            "model" | "prompt" | "image_urls" | "user" | "stream"
        ) && !allowed.contains(&key.as_str())
        {
            return Err(format!(
                "image model {model} does not support parameter {key}"
            ));
        }
    }
    if body
        .get("stream")
        .is_some_and(|value| value.as_bool() != Some(false))
    {
        return Err("image endpoint returns final images; stream must be false".into());
    }
    if body
        .get("user")
        .is_some_and(|value| value.as_str().is_none())
    {
        return Err("image user must be a string".into());
    }
    Ok(())
}
