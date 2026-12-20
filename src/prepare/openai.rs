use crate::*;

pub(crate) fn prepare_openai_compatible(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
    legacy_completion_chat_adapter: bool,
    session_key: Option<&str>,
) -> Result<PreparedRequest, String> {
    let base_url = resolved_provider_base_url(config)?;
    let direct = matches!(
        shape,
        ClientShape::OpenAiChat
            | ClientShape::OpenAiCompletion
            | ClientShape::OpenAiResponses
            | ClientShape::Embeddings
            | ClientShape::AudioSpeech
            | ClientShape::ImageGeneration
            | ClientShape::ImageEdit
            | ClientShape::VideoGeneration
            | ClientShape::SystemOne
    ) && !legacy_completion_chat_adapter;
    let (path, mut output) = if legacy_completion_chat_adapter {
        (
            "/chat/completions".to_string(),
            legacy_completion_chat_request(model, body)?,
        )
    } else if direct {
        // fal hosts each model at its own queue path: the upstream model id IS
        // the URL path (e.g. /minimax/h3-max/text-to-video).
        let fal_queue = config.kind == "fal";
        let path = if fal_queue {
            format!("/{model}")
        } else {
            match shape {
                ClientShape::OpenAiChat => "/chat/completions".to_string(),
                ClientShape::OpenAiCompletion => "/completions".to_string(),
                ClientShape::OpenAiResponses => "/responses".to_string(),
                ClientShape::Embeddings => "/embeddings".to_string(),
                ClientShape::AudioSpeech => "/audio/speech".to_string(),
                ClientShape::ImageGeneration => "/images/generations".to_string(),
                // JSON edits (references as `image_urls` data URLs) for OpenAI-compatible
                // image servers; multipart edits keep their raw body elsewhere.
                ClientShape::ImageEdit => "/images/edits".to_string(),
                ClientShape::VideoGeneration => "/videos/generations".to_string(),
                ClientShape::SystemOne => "/systemone".to_string(),
                _ => unreachable!(),
            }
        };
        let mut output = if shape == ClientShape::SystemOne {
            let mut request = object([
                ("model", Json::string(model)),
                (
                    "state",
                    body.get("state").cloned().ok_or("systemone needs state")?,
                ),
                (
                    "questions",
                    body.get("questions")
                        .cloned()
                        .ok_or("systemone needs questions")?,
                ),
            ]);
            if let Some(assets) = body.get("assets")
                && let Json::Object(fields) = &mut request
            {
                fields.insert("assets".into(), assets.clone());
            }
            request
        } else {
            body.clone()
        };
        if let Some(value) = output.get_mut("model") {
            *value = Json::string(model);
        }
        if !fal_queue {
            strip_zero_output_caps(&mut output);
            normalize_openai_token_limit(shape, model, &mut output);
        }
        (path, output)
    } else {
        (
            "/chat/completions".to_string(),
            openai_chat_request(
                model,
                canonical_messages(shape, body)?,
                requested_output_cap(body),
                false,
            ),
        )
    };
    if config.kind != "fal" {
        request_terminal_usage(&mut output);
        request_prompt_cache_key(shape, &base_url, session_key, &mut output);
    }
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!("{}{}", base_url.trim_end_matches('/'), path),
        method: "POST".to_string(),
        headers,
        body: output.encode().into_bytes(),
        direct,
        legacy_completion_chat_adapter,
        provider_shape: "openai".to_string(),
        adapter: None,
    })
}

pub(crate) fn prepare_openai_multipart(
    config: &ProviderConfig,
    path: &str,
    content_type: &str,
    body: &[u8],
    model: &str,
    deployment_params: &Json,
) -> Result<PreparedRequest, String> {
    if config.protocol != "openai" {
        return Err("multipart media requests require an OpenAI-compatible provider".to_string());
    }
    let base_url = resolved_provider_base_url(config)?;
    let body = rewrite_multipart_model(body, content_type, model)?;
    let defaults = multipart_default_fields(deployment_params);
    let body = inject_missing_multipart_fields(&body, content_type, &defaults)?;
    let mut headers = vec![("Content-Type".to_string(), content_type.to_string())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!(
            "{}{}",
            base_url.trim_end_matches('/'),
            path.strip_prefix("/v1")
                .ok_or_else(|| "invalid OpenAI media route".to_string())?
        ),
        method: "POST".to_string(),
        headers,
        body,
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "openai".to_string(),
        adapter: None,
    })
}

/// Scalar upstream options from deployment params safe to inject as multipart
/// defaults when the caller omitted them (e.g. resolution, thinking_level).
fn multipart_default_fields(params: &Json) -> Vec<(String, String)> {
    let Some(overrides) = params.as_object() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, value) in overrides {
        if super::dispatch::retired_deployment_option(key)
            || super::dispatch::caller_owned_response_option(ClientShape::ImageEdit, key)
            || is_deployed_cap_key(key)
            || matches!(
                key.as_str(),
                "headers"
                    | "capabilities"
                    | "generation_capabilities"
                    | "defaults"
                    | "default_reasoning_effort"
                    | "reasoning_profile"
                    | "model_card"
                    | "routing_metadata"
                    | "systemone"
                    | "extra_body"
                    | "mainline_model"
                    | "model"
                    | "prompt"
                    | "image"
                    | "image[]"
                    | "images"
                    | "images[]"
                    | "mask"
                    | "require_image_accounting"
                    | "max_upstream_attempts"
                    | "require_metering"
                    | "max_cost_usd"
            )
        {
            continue;
        }
        let scalar = match value {
            Json::String(s) if !s.is_empty() => Some(s.clone()),
            Json::Bool(b) => Some(b.to_string()),
            Json::Number(n) => Some(n.to_string()),
            _ => None,
        };
        if let Some(text) = scalar {
            out.push((key.clone(), text));
        }
    }
    out
}

/// Only api.openai.com documents prompt_cache_key; other OpenAI-compatible
/// providers (z.ai, deepseek, kimi, ...) have no such contract, so the
/// gateway session key is never injected on their routes.
fn is_true_openai(base_url: &str) -> bool {
    split_http_url(base_url)
        .map(|(host, _)| host == "api.openai.com")
        .unwrap_or(false)
}

/// Carry the derived session key as prompt_cache_key on true OpenAI chat and
/// native Responses requests when the caller set none, so the provider keeps
/// one prompt cache entry per gateway session.
fn request_prompt_cache_key(
    shape: ClientShape,
    base_url: &str,
    session_key: Option<&str>,
    output: &mut Json,
) {
    if !matches!(
        shape,
        ClientShape::OpenAiChat | ClientShape::OpenAiResponses
    ) || !is_true_openai(base_url)
        || output.get("prompt_cache_key").is_some()
    {
        return;
    }
    if let Some(session_key) = session_key
        && let Json::Object(fields) = output
    {
        fields.insert("prompt_cache_key".to_string(), Json::string(session_key));
    }
}

/// Ask OpenAI-compatible chat streams to carry the terminal usage chunk: the
/// gateway consumes it internally for accounting. The client contract is
/// unchanged, and the caller's own stream_options always win.
fn request_terminal_usage(output: &mut Json) {
    if output.get("stream").and_then(Json::as_bool) != Some(true)
        || output.get("messages").and_then(Json::as_array).is_none()
        || output
            .get("stream_options")
            .is_some_and(|options| options.get("include_usage").is_some())
    {
        return;
    }
    let Json::Object(fields) = output else {
        return;
    };
    let mut options = match fields.remove("stream_options") {
        Some(Json::Object(options)) => options,
        // An invalid stream_options value stays caller-owned; the upstream
        // rejects it exactly as it would without this injection.
        Some(other) => {
            fields.insert("stream_options".to_string(), other);
            return;
        }
        None => Json::object(),
    };
    options.insert("include_usage".to_string(), Json::Bool(true));
    fields.insert("stream_options".to_string(), Json::Object(options));
}

pub(crate) fn normalize_openai_token_limit(shape: ClientShape, model: &str, body: &mut Json) {
    if shape != ClientShape::OpenAiChat || !uses_max_completion_tokens(model) {
        return;
    }
    let Json::Object(values) = body else {
        return;
    };
    let max_tokens = values.remove("max_tokens");
    if !values.contains_key("max_completion_tokens")
        && let Some(max_tokens) = max_tokens
    {
        values.insert("max_completion_tokens".to_string(), max_tokens);
    }
}

pub(crate) fn uses_max_completion_tokens(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model.starts_with("gpt-6")
        || model.starts_with("gpt-5")
        || model == "o1"
        || model.starts_with("o1-")
        || model == "o3"
        || model.starts_with("o3-")
        || model == "o4"
        || model.starts_with("o4-")
}

pub fn openai_chat_request(
    model: &str,
    messages: Vec<CanonicalMessage>,
    cap: Option<u64>,
    stream: bool,
) -> Json {
    let mut output = Json::object();
    output.insert("model".to_string(), Json::string(model));
    output.insert(
        "messages".to_string(),
        Json::Array(
            messages
                .into_iter()
                .map(|message| {
                    object([
                        ("role", Json::string(message.role)),
                        ("content", Json::string(message.content)),
                    ])
                })
                .collect(),
        ),
    );
    if let Some(cap) = cap {
        output.insert("max_tokens".to_string(), Json::number(cap));
    }
    output.insert("stream".to_string(), Json::Bool(stream));
    Json::Object(output)
}

#[cfg(test)]
mod tests;
