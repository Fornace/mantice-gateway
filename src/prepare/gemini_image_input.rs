//! Exact native input for the explicitly opted-in image accounting path.
use crate::*;

/// Validate before using the shared native translator. Unmapped controls must
/// fail here rather than disappear when OpenAI compatibility is bypassed.
pub(super) fn validate(body: &Json) -> Result<(), String> {
    let fields = body
        .as_object()
        .ok_or("Gemini counted request must be an object")?;
    for key in fields.keys() {
        if !matches!(
            key.as_str(),
            "model"
                | "messages"
                | "response_format"
                | "max_tokens"
                | "max_output_tokens"
                | "max_completion_tokens"
                | "temperature"
                | "top_p"
                | "top_k"
                | "n"
                | "presence_penalty"
                | "frequency_penalty"
                | "seed"
                | "stop"
                | "thinking"
                | "reasoning_effort"
                | "stream"
                | "require_image_accounting"
        ) {
            return Err(format!(
                "Gemini counted request cannot preserve field: {key}"
            ));
        }
    }
    if let Some(thinking) = body.get("thinking") {
        let fields = thinking
            .as_object()
            .ok_or("Gemini thinking must be an object")?;
        if !fields.contains_key("thinkingLevel") {
            return Err("Gemini counted thinking requires thinkingLevel".into());
        }
        for key in fields.keys() {
            if !matches!(
                key.as_str(),
                "thinkingLevel" | "thinkingBudget" | "includeThoughts"
            ) {
                return Err(format!("unsupported Gemini thinking field: {key}"));
            }
        }
    }
    let messages = body
        .get("messages")
        .and_then(Json::as_array)
        .ok_or("Gemini counted messages must be an array")?;
    let mut images = 0;
    for message in messages {
        let fields = message
            .as_object()
            .ok_or("Gemini message must be an object")?;
        for key in fields.keys() {
            if !matches!(key.as_str(), "role" | "content") {
                return Err(format!(
                    "Gemini counted message cannot preserve field: {key}"
                ));
            }
        }
        match message.get("role").and_then(Json::as_str) {
            Some("user" | "assistant" | "system" | "developer") => {}
            _ => return Err("Gemini counted message role is unsupported".into()),
        }
        if let Some(parts) = message.get("content").and_then(Json::as_array) {
            for part in parts {
                let fields = part
                    .as_object()
                    .ok_or("Gemini content part must be an object")?;
                match part.get("type").and_then(Json::as_str) {
                    Some("text" | "input_text" | "output_text") => {
                        if fields
                            .keys()
                            .any(|key| !matches!(key.as_str(), "type" | "text"))
                        {
                            return Err("Gemini counted text part has unsupported fields".into());
                        }
                    }
                    Some("image_url") => {
                        if fields
                            .keys()
                            .any(|key| !matches!(key.as_str(), "type" | "image_url"))
                        {
                            return Err("Gemini counted image part has unsupported fields".into());
                        }
                        let image = part.get("image_url").ok_or("missing image_url")?;
                        if let Some(fields) = image.as_object()
                            && fields.keys().any(|key| key != "url")
                        {
                            return Err(
                                "Gemini counted image_url cannot preserve detail or extra fields"
                                    .into(),
                            );
                        }
                        let url = image
                            .as_str()
                            .or_else(|| image.get("url").and_then(Json::as_str))
                            .ok_or("Gemini image_url must contain a URL string")?;
                        let data = url
                            .strip_prefix("data:image/")
                            .ok_or("image_accounting_requires_inline_images")?;
                        let (mime, payload) = data
                            .split_once(";base64,")
                            .ok_or("Gemini counted image requires base64 data URL")?;
                        if !matches!(mime, "png" | "jpeg" | "webp" | "heic" | "heif")
                            || payload.is_empty()
                        {
                            return Err(
                                "Gemini counted image MIME or payload is unsupported".into()
                            );
                        }
                        if matches!(
                            message.get("role").and_then(Json::as_str),
                            Some("system" | "developer")
                        ) {
                            return Err("Gemini systemInstruction supports text only".into());
                        }
                        images += 1;
                    }
                    _ => return Err("Gemini counted content part type is unsupported".into()),
                }
            }
        }
    }
    if images == 0 {
        return Err("Gemini counted request requires an inline image".into());
    }
    Ok(())
}

/// Native JSON Schema is used verbatim, never the lossy tool Schema converter.
pub(super) fn response_format(body: &Json, config: &mut Json) -> Result<(), String> {
    let Some(format) = body.get("response_format") else {
        return Ok(());
    };
    let fields = format
        .as_object()
        .ok_or("Gemini response_format must be an object")?;
    for key in fields.keys() {
        if !matches!(key.as_str(), "type" | "json_schema") {
            return Err(format!("unsupported Gemini response_format field: {key}"));
        }
    }
    let Json::Object(config) = config else {
        return Err("missing Gemini generationConfig".into());
    };
    match format.get("type").and_then(Json::as_str) {
        Some("text") if fields.len() == 1 => return Ok(()),
        Some("json_object") if fields.len() == 1 => {}
        Some("json_schema") => {
            let wrapper = format
                .get("json_schema")
                .and_then(Json::as_object)
                .ok_or("Gemini response_format.json_schema must be an object")?;
            for key in wrapper.keys() {
                if !matches!(key.as_str(), "name" | "description" | "strict" | "schema") {
                    return Err(format!("unsupported Gemini json_schema field: {key}"));
                }
            }
            if wrapper
                .get("strict")
                .is_some_and(|value| value.as_bool().is_none())
            {
                return Err("Gemini json_schema.strict must be boolean".into());
            }
            if wrapper
                .get("name")
                .is_some_and(|value| value.as_str().is_none())
            {
                return Err("Gemini json_schema.name must be a string".into());
            }
            // OpenAI's envelope name is a client label, not a schema rule.
            // Its description is a model instruction with no native envelope
            // counterpart; rejecting it avoids silently losing that instruction.
            if wrapper.contains_key("description") {
                return Err(
                    "Gemini counted json_schema cannot preserve envelope description".into(),
                );
            }
            let schema = wrapper
                .get("schema")
                .ok_or("Gemini JSON schema missing schema")?;
            validate_schema(schema)?;
            config.insert("responseJsonSchema".into(), schema.clone());
        }
        _ => return Err("Gemini counted response_format is unsupported".into()),
    }
    config.insert("responseMimeType".into(), Json::string("application/json"));
    Ok(())
}

fn validate_schema(schema: &Json) -> Result<(), String> {
    let fields = schema
        .as_object()
        .ok_or("Gemini JSON schema must be an object")?;
    for (key, value) in fields {
        match key.as_str() {
            "type" | "format" | "title" | "description" | "enum" | "required" | "minItems"
            | "maxItems" | "minLength" | "maxLength" | "minimum" | "maximum"
            | "propertyOrdering" => {}
            "properties" | "$defs" => {
                for child in value
                    .as_object()
                    .ok_or("Gemini schema properties must be an object")?
                    .values()
                {
                    validate_schema(child)?;
                }
            }
            "items" => validate_schema(value)?,
            "additionalProperties" if value.as_bool().is_some() => {}
            "additionalProperties" => validate_schema(value)?,
            "anyOf" | "prefixItems" => {
                for child in value
                    .as_array()
                    .ok_or("Gemini schema alternatives must be an array")?
                {
                    validate_schema(child)?;
                }
            }
            // oneOf is interpreted as anyOf, and recursive refs are truncated
            // by Gemini. Neither preserves an exact strict-schema contract.
            _ => {
                return Err(format!(
                    "Gemini counted schema cannot preserve keyword: {key}"
                ));
            }
        }
    }
    Ok(())
}

/// Count the exact provider-bound wire body. No inference, estimates, or reserve
/// are substituted for Google's countTokens totalTokens. The caller owns limits.
pub(crate) fn native_count(prepared: &PreparedRequest) -> Result<u64, String> {
    if prepared.provider_shape != "gemini" || prepared.method != "POST" {
        return Err("image_accounting_unavailable: expected native Gemini POST".into());
    }
    let endpoint = prepared
        .url
        .strip_suffix(":generateContent")
        .ok_or("image_accounting_unavailable: expected Gemini generateContent URL")?;
    let (_, model) = endpoint
        .rsplit_once("/models/")
        .ok_or("image_accounting_unavailable: missing Gemini model identity")?;
    if model.is_empty() || model.contains(['/', '?', '#', '%']) {
        return Err("image_accounting_unavailable: unsupported Gemini model identity".into());
    }
    let mut native = Json::parse(&prepared.body)?;
    let Json::Object(fields) = &mut native else {
        return Err("Gemini native body must be an object".into());
    };
    if fields.contains_key("model") {
        return Err("Gemini native body unexpectedly contains model identity".into());
    }
    fields.insert("model".into(), Json::string(format!("models/{model}")));
    let counted = upstream_http::request(
        "POST",
        &format!("{endpoint}:countTokens"),
        &prepared.headers,
        object([("generateContentRequest", native)])
            .encode()
            .as_bytes(),
        30_000,
        5_000,
        upstream_http::Limits::default(),
    )
    .map_err(|error| format!("image token count transport: {}", error.code()))?;
    if counted.status != 200 {
        return Err(format!(
            "image token count HTTP {}; no inference submitted",
            counted.status
        ));
    }
    Json::parse(&counted.body)?
        .get("totalTokens")
        .and_then(Json::as_u64)
        .ok_or_else(|| "image token count invalid: expected nonnegative integer totalTokens".into())
}
