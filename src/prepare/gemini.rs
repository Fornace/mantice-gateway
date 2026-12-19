use crate::*;

pub(crate) fn prepare_gemini(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    if matches!(shape, ClientShape::ImageGeneration | ClientShape::ImageEdit) {
        return gemini_images::prepare(config, shape, model, body);
    }
    // Gemini exposes an OpenAI-compatible chat endpoint. Keep OpenAI tool and
    // multimodal messages in that schema instead of flattening them to text.
    // Flattening tool declarations made generateContent return HTTP 200 with
    // MALFORMED_FUNCTION_CALL and an empty completion.
    if shape == ClientShape::OpenAiChat
        && (provider_adapters::request_uses_tools(body)
            || provider_adapters::request_has_non_text_parts(body))
    {
        return prepare_gemini_openai_chat(config, model, body);
    }
    if provider_adapters::request_uses_tools(body) {
        return Err(
            "Gemini native adapter cannot translate tools for this client shape".to_string(),
        );
    }
    if provider_adapters::request_has_non_text_parts(body) {
        return Err(
            "Gemini native adapter cannot translate multimodal content for this client shape"
                .to_string(),
        );
    }
    prepare_gemini_native(config, shape, model, body)
}

/// Explicit image-accounting opt-in. The caller owns flag admission; ordinary
/// text/tool traffic retains the existing transport selection above.
pub(crate) fn prepare_gemini_counted(
    config: &ProviderConfig,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    super::gemini_image_input::validate(body)?;
    let mut prepared = prepare_gemini_native(config, ClientShape::OpenAiChat, model, body)?;
    let mut native = Json::parse(&prepared.body)?;
    let generation = native
        .get_mut("generationConfig")
        .ok_or("Gemini native request missing generationConfig")?;
    super::gemini_image_input::response_format(body, generation)?;
    prepared.body = native.encode().into_bytes();
    Ok(prepared)
}

pub fn prepare_gemini_native(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let base_url = resolved_provider_base_url(config)?;
    if shape == ClientShape::Embeddings {
        // Array inputs were flattened to an empty string by the generic text
        // extractor, so every OpenAI-style batch embedding died upstream with
        // "empty Part". The dedicated translator owns the full contract.
        return gemini_embeddings::prepare(config, model, body);
    }
    let (contents, system_parts) = if shape == ClientShape::OpenAiChat {
        super::gemini_chat::gemini_chat_messages(body)?
    } else {
        let mut contents = Vec::new();
        let mut system_parts = Vec::new();
        for message in canonical_messages(shape, body)? {
            if message.role == "system" {
                system_parts.push(object([("text", Json::string(message.content))]));
            } else {
                contents.push(object([
                    (
                        "role",
                        Json::string(if message.role == "assistant" {
                            "model"
                        } else {
                            "user"
                        }),
                    ),
                    (
                        "parts",
                        Json::Array(vec![object([("text", Json::string(message.content))])]),
                    ),
                ]));
            }
        }
        (contents, system_parts)
    };
    let mut output = Json::object();
    output.insert("contents".to_string(), Json::Array(contents));
    if !system_parts.is_empty() {
        output.insert(
            "systemInstruction".to_string(),
            object([("parts", Json::Array(system_parts))]),
        );
    }
    if shape == ClientShape::OpenAiChat
        && let Some(tools) = super::gemini_chat::gemini_tools(body)?
    {
        output.insert("tools".to_string(), tools);
    }
    if shape == ClientShape::OpenAiChat
        && let Some(tool_config) = super::gemini_chat::gemini_tool_config(body)?
    {
        output.insert("toolConfig".to_string(), tool_config);
    }
    let mut generation_config = Json::object();
    // maxOutputTokens is optional: when the caller named no positive cap the
    // field is omitted and the model's own output_token_limit applies.
    if let Some(cap) = requested_output_cap(body) {
        generation_config.insert("maxOutputTokens".to_string(), Json::number(cap));
    }
    for (source, target) in [
        ("temperature", "temperature"),
        ("top_p", "topP"),
        ("top_k", "topK"),
        ("n", "candidateCount"),
        ("presence_penalty", "presencePenalty"),
        ("frequency_penalty", "frequencyPenalty"),
        ("seed", "seed"),
    ] {
        if let Some(value) = body.get(source) {
            generation_config.insert(target.to_string(), value.clone());
        }
    }
    if let Some(stop) = body.get("stop") {
        let values = match stop {
            Json::String(value) => Json::Array(vec![Json::string(value)]),
            Json::Array(_) => stop.clone(),
            _ => return Err("Gemini stop must be a string or array".to_string()),
        };
        generation_config.insert("stopSequences".to_string(), values);
    }
    if body
        .get("response_format")
        .and_then(|format| format.get("type"))
        .and_then(Json::as_str)
        == Some("json_object")
    {
        generation_config.insert(
            "responseMimeType".to_string(),
            Json::string("application/json"),
        );
    }
    if let Some(thinking) = body
        .get("thinking")
        .filter(|value| value.get("thinkingLevel").is_some())
    {
        generation_config.insert("thinkingConfig".into(), thinking.clone());
    } else if (model.to_ascii_lowercase().starts_with("gemini-3.")
        || model.to_ascii_lowercase().starts_with("gemini-4")
        || model.to_ascii_lowercase().starts_with("gemini-helium"))
        && let Some(effort) = body.get("reasoning_effort").and_then(Json::as_str)
    {
        let level = match effort.to_ascii_lowercase().as_str() {
            "minimal" => "MINIMAL",
            "low" => "LOW",
            "medium" => "MEDIUM",
            "high" => "HIGH",
            "xhigh" | "max" if supports_gemini_xhigh(model) => "XHIGH",
            "xhigh" | "max" => "HIGH",
            _ => return Err(format!("unsupported Gemini 3 reasoning effort: {effort}")),
        };
        generation_config.insert(
            "thinkingConfig".to_string(),
            object([
                ("includeThoughts", Json::Bool(true)),
                ("thinkingLevel", Json::string(level)),
            ]),
        );
    }
    output.insert(
        "generationConfig".to_string(),
        Json::Object(generation_config),
    );
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!(
            "{}/v1beta/models/{}:generateContent",
            base_url.trim_end_matches('/'),
            url_encode(model)
        ),
        method: "POST".to_string(),
        headers,
        body: Json::Object(output).encode().into_bytes(),
        direct: false,
        legacy_completion_chat_adapter: false,
        provider_shape: "gemini".to_string(),
        adapter: None,
    })
}

fn prepare_gemini_openai_chat(
    config: &ProviderConfig,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let mut compatible = config.clone();
    compatible.kind = "openai".to_string();
    compatible.protocol = "openai".to_string();
    compatible.auth_kind = "bearer".to_string();
    compatible.base_url = format!(
        "{}/v1beta/openai",
        resolved_provider_base_url(config)?.trim_end_matches('/')
    );

    let mut output = body.clone();
    sanitize_gemini_openai_request(&mut output)?;
    clamp_gemini_output_tokens(&mut output);
    prepare_openai_compatible(
        &compatible,
        ClientShape::OpenAiChat,
        model,
        &output,
        false,
        None,
    )
}

/// Google's OpenAI-compatible endpoint is strict about unknown request
/// fields and reasoning values, and requires signed trailing function calls.
fn sanitize_gemini_openai_request(body: &mut Json) -> Result<(), String> {
    if let Some(config) = google_thinking_config(body) {
        if config.as_object().is_none() {
            return Err("Gemini thinking_config must be an object".to_string());
        }
        if body.get("thinking").is_some()
            || (body.get("reasoning_effort").is_some()
                && (config.get("thinking_level").is_some()
                    || config.get("thinking_budget").is_some()))
        {
            return Err("conflicting Gemini reasoning controls".to_string());
        }
    }
    let Json::Object(fields) = body else {
        return Err("Gemini chat request must be an object".to_string());
    };
    translate_gemini_openai_thinking(fields)?;
    // Google caches matching prefixes implicitly. OpenAI cache hints are not
    // Gemini cache resource names. Preserve messages, tools and extra_body.google.
    for key in ["store", "prompt_cache_key", "prompt_cache_retention"] {
        fields.remove(key);
    }
    // The compat endpoint fronts the same Schema proto as generateContent, so a
    // tool declaration crossing either Gemini transport gets the same treatment.
    if let Some(Json::Array(tools)) = fields.get_mut("tools") {
        for tool in tools {
            let Some(function) = tool.get_mut("function") else {
                continue;
            };
            let Json::Object(function) = function else {
                continue;
            };
            if let Some(parameters) = function.get("parameters") {
                let converted = super::gemini_schema::gemini_schema(parameters);
                function.insert("parameters".to_string(), converted);
            }
        }
    }
    if let Some(effort) = fields.get("reasoning_effort").and_then(Json::as_str) {
        let normalized = match effort.to_ascii_lowercase().as_str() {
            "max" | "xhigh" => "high",
            _ => effort,
        };
        if normalized != effort {
            fields.insert("reasoning_effort".to_string(), Json::string(normalized));
        }
    }
    // Signature restoration is owned by inference admission, where SQLite and
    // the principal-bound session scope are available for both Gemini transports.
    Ok(())
}

/// Route reasoning is represented in the native Gemini dialect until transport
/// selection. The OpenAI endpoint accepts it only under extra_body.google, and
/// forbids combining thinking_level/budget with reasoning_effort.
fn translate_gemini_openai_thinking(fields: &mut BTreeMap<String, Json>) -> Result<(), String> {
    let Some(thinking) = fields.remove("thinking") else {
        return Ok(());
    };
    let thinking = thinking
        .as_object()
        .ok_or("Gemini thinking config must be an object")?;
    let mut translated = Json::object();
    for (key, value) in thinking {
        let target = match key.as_str() {
            "thinkingLevel" => "thinking_level",
            "thinkingBudget" => "thinking_budget",
            "includeThoughts" => "include_thoughts",
            _ => return Err(format!("unsupported Gemini thinking field: {key}")),
        };
        let value = if key == "thinkingLevel" {
            Json::string(
                value
                    .as_str()
                    .ok_or("Gemini thinking level must be a string")?
                    .to_ascii_lowercase(),
            )
        } else {
            value.clone()
        };
        translated.insert(target.to_string(), value);
    }
    let extra = fields
        .entry("extra_body".to_string())
        .or_insert_with(|| Json::Object(Json::object()));
    let Json::Object(extra) = extra else {
        return Err("Gemini extra_body must be an object".to_string());
    };
    let google = extra
        .entry("google".to_string())
        .or_insert_with(|| Json::Object(Json::object()));
    let Json::Object(google) = google else {
        return Err("Gemini extra_body.google must be an object".to_string());
    };
    let config = google
        .entry("thinking_config".to_string())
        .or_insert_with(|| Json::Object(Json::object()));
    let Json::Object(config) = config else {
        return Err("Gemini thinking_config must be an object".to_string());
    };
    config.extend(translated);
    if config.contains_key("thinking_level") || config.contains_key("thinking_budget") {
        fields.remove("reasoning_effort");
    }
    Ok(())
}

fn clamp_gemini_output_tokens(body: &mut Json) {
    let Json::Object(fields) = body else {
        return;
    };
    for key in ["max_tokens", "max_completion_tokens"] {
        if let Some(value) = fields.get_mut(key)
            && value.as_u64().is_some_and(|tokens| tokens > 65_536)
        {
            *value = Json::number(65_536);
        }
    }
}
