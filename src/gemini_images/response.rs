use super::*;

pub(crate) fn failed_response(value: &Json, message: &str) -> HttpResponse {
    super::failure::failed_response(value, message)
}

/// Preserve provider identity, metering and candidate metadata alongside the
/// Images API data. Never substitute a MIME or manufacture token counts.
pub(crate) fn openai_response(value: &Json) -> Result<Json, String> {
    if let Some(error) = value.get("error") {
        return Err(format!("Gemini image provider error: {}", error.encode()));
    }
    if let Some(feedback) = value.get("promptFeedback")
        && feedback
            .get("blockReason")
            .and_then(Json::as_str)
            .is_some_and(|reason| reason != "BLOCK_REASON_UNSPECIFIED")
    {
        return Err(format!(
            "Gemini image prompt blocked: {}",
            feedback.encode()
        ));
    }
    let candidates = value
        .get("candidates")
        .and_then(Json::as_array)
        .ok_or("Gemini image response is missing candidates")?;
    let mut images = Vec::new();
    let mut metadata = Vec::new();
    for candidate in candidates {
        let mut info: BTreeMap<_, _> = candidate
            .as_object()
            .ok_or("Gemini candidate must be an object")?
            .iter()
            .filter(|(key, _)| key.as_str() != "content")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        let reason = candidate
            .get("finishReason")
            .and_then(Json::as_str)
            .ok_or("Gemini image candidate is missing a terminal finishReason")?;
        if reason != "STOP" {
            return Err(format!(
                "Gemini image generation failed: {}",
                Json::Object(info).encode()
            ));
        }
        let mut texts = Vec::new();
        if let Some(content) = candidate.get("content") {
            let parts = content
                .get("parts")
                .and_then(Json::as_array)
                .ok_or("Gemini candidate content is missing parts")?;
            for part in parts {
                part.as_object()
                    .ok_or("Gemini content part must be an object")?;
                if let Some(thought) = part.get("thought") {
                    if thought
                        .as_bool()
                        .ok_or("Gemini thought flag must be a boolean")?
                    {
                        continue;
                    }
                }
                if let Some(text) = part.get("text") {
                    texts.push(Json::string(
                        text.as_str().ok_or("Gemini text part must be a string")?,
                    ));
                }
                if part.get("fileData").is_some() || part.get("file_data").is_some() {
                    return Err(
                        "Gemini image response used file delivery instead of inline image data"
                            .into(),
                    );
                }
                let Some(inline) = part.get("inlineData").or_else(|| part.get("inline_data"))
                else {
                    continue;
                };
                let inline = inline
                    .as_object()
                    .ok_or("Gemini inlineData must be an object")?;
                let data = inline
                    .get("data")
                    .and_then(Json::as_str)
                    .ok_or("Gemini inline image data must be a string")?;
                references::validate_base64(data)?;
                let mime = inline
                    .get("mimeType")
                    .or_else(|| inline.get("mime_type"))
                    .and_then(Json::as_str)
                    .ok_or("Gemini image response is missing mimeType")?;
                if !contract::REFERENCE_MIMES.contains(&mime) {
                    return Err(format!("unsupported Gemini image response MIME: {mime}"));
                }
                let mut image = Json::object();
                image.insert("b64_json".into(), Json::string(data));
                image.insert("mime_type".into(), Json::string(mime));
                if let Some(index) = candidate.get("index") {
                    image.insert("candidate_index".into(), index.clone());
                }
                if let Some(signature) = part
                    .get("thoughtSignature")
                    .or_else(|| part.get("thought_signature"))
                {
                    let signature = signature
                        .as_str()
                        .ok_or("Gemini thoughtSignature must be a string")?;
                    image.insert("thought_signature".into(), Json::string(signature));
                }
                images.push(Json::Object(image));
            }
        }
        if !texts.is_empty() {
            info.insert("text".into(), Json::Array(texts));
        }
        metadata.push(Json::Object(info));
    }
    if images.is_empty() {
        return Err(format!(
            "Gemini image response contained no final image output: {}",
            object([
                ("candidates", Json::Array(metadata)),
                (
                    "promptFeedback",
                    value.get("promptFeedback").cloned().unwrap_or(Json::Null)
                )
            ])
            .encode()
        ));
    }
    let mut output = Json::object();
    output.insert("created".into(), Json::number(unix_seconds()));
    output.insert("data".into(), Json::Array(images));
    output.insert("candidates".into(), Json::Array(metadata));
    for key in [
        "responseId",
        "modelVersion",
        "usageMetadata",
        "promptFeedback",
        "modelStatus",
    ] {
        if let Some(value) = value.get(key) {
            output.insert(key.into(), value.clone());
        }
    }
    if let Some(id) = value.get("responseId") {
        output.insert("id".into(), id.clone());
    }
    if let Some(model) = value.get("modelVersion") {
        output.insert("model".into(), model.clone());
    }
    if let Some(usage) = value.get("usageMetadata") {
        output.insert("usage".into(), normalized_usage(usage)?);
    }
    Ok(Json::Object(output))
}

fn normalized_usage(metadata: &Json) -> Result<Json, String> {
    metadata
        .as_object()
        .ok_or("Gemini usageMetadata must be an object")?;
    let mut usage = Json::object();
    for (source, target) in [
        ("promptTokenCount", "input_tokens"),
        ("candidatesTokenCount", "output_tokens"),
        ("totalTokenCount", "total_tokens"),
    ] {
        if let Some(value) = metadata.get(source) {
            value
                .as_u64()
                .ok_or_else(|| format!("Gemini {source} must be a nonnegative integer"))?;
            usage.insert(target.into(), value.clone());
        }
    }
    for (source, target) in [
        ("cachedContentTokenCount", "cached_tokens"),
        ("thoughtsTokenCount", "reasoning_tokens"),
        ("toolUsePromptTokenCount", "tool_input_tokens"),
    ] {
        if let Some(value) = metadata.get(source) {
            value
                .as_u64()
                .ok_or_else(|| format!("Gemini {source} must be a nonnegative integer"))?;
            usage.insert(target.into(), value.clone());
        }
    }
    for (source, target) in [
        ("promptTokensDetails", "input_tokens_details"),
        ("candidatesTokensDetails", "output_tokens_details"),
        ("cacheTokensDetails", "cache_tokens_details"),
        ("toolUsePromptTokensDetails", "tool_input_tokens_details"),
        ("serviceTier", "service_tier"),
    ] {
        if let Some(value) = metadata.get(source) {
            usage.insert(target.into(), value.clone());
        }
    }
    Ok(Json::Object(usage))
}
