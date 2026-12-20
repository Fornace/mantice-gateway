use crate::*;

/// pi's own client identity, in the exact format every pi adapter sends:
/// `pi (<platform> <release>; <arch>)`. Every request the gateway forwards
/// originates from a pi session, so the gateway presents as pi upstream.
pub fn pi_client_identity() -> &'static str {
    static IDENTITY: OnceLock<String> = OnceLock::new();
    IDENTITY.get_or_init(|| {
        let release = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .map(|value| value.trim().to_string())
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_default();
        if release.is_empty() {
            format!("pi ({}; {})", std::env::consts::OS, std::env::consts::ARCH)
        } else {
            format!(
                "pi ({} {}; {})",
                std::env::consts::OS,
                release,
                std::env::consts::ARCH
            )
        }
    })
}

/// Stamp pi's identity on an upstream request that carries no client identity
/// of its own. `User-Agent` is the standard identification header; `n` is the
/// header pi itself sends. Deployment headers are applied after this.
fn apply_pi_identity(headers: &mut Vec<(String, String)>) {
    if headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("user-agent") || name.eq_ignore_ascii_case("n"))
    {
        return;
    }
    let identity = pi_client_identity();
    headers.push(("User-Agent".to_string(), identity.to_string()));
    headers.push(("n".to_string(), identity.to_string()));
}

pub(crate) fn prepare_request(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
    legacy_completion_chat_adapter: bool,
    session_key: Option<&str>,
) -> Result<PreparedRequest, String> {
    let image_shape = matches!(shape, ClientShape::ImageGeneration | ClientShape::ImageEdit);
    if image_shape && (model == "reve-image" || config.base_url.contains("api.reve.com")) {
        return Err(
            "Reve image API is unavailable at the configured endpoint; no current option contract"
                .into(),
        );
    }
    let mut prepared = if let Some(result) =
        plugin::active_plugin().prepare_request(plugin::PrepareRequest {
            config,
            shape,
            model,
            body,
            session_key,
        }) {
        return result;
    } else if plugin_servers::external_account(config) {
        return Err("no plugin server owns this provider".into());
    } else if image_shape
        && config.protocol == "openai"
        && (model.starts_with("gpt-image-") || model == "chatgpt-image-latest")
        && config.kind != "fal"
    {
        prepare_openai_image(config, shape, model, body)?
    } else {
        match config.kind.as_str() {
            "anthropic" => prepare_anthropic(config, shape, model, body, session_key)?,
            "gemini" => prepare_gemini(config, shape, model, body)?,
            "bedrock" => prepare_bedrock(config, shape, model, body)?,
            "elevenlabs" => prepare_elevenlabs(config, model, body)?,
            "cartesia" => cartesia::prepare(config, model, body)?,
            "minimax" if shape == ClientShape::VideoGeneration => {
                super::minimax::prepare(config, model, body)?
            }
            "fal" => match shape {
                ClientShape::ImageEdit | ClientShape::AudioTranscription => {
                    prepare_fal_sync(config, shape, model, body)?
                }
                ClientShape::MediaTask => prepare_fal_media_task(config, model, body)?,
                _ => prepare_openai_compatible(
                    config,
                    shape,
                    model,
                    body,
                    legacy_completion_chat_adapter,
                    session_key,
                )?,
            },
            _ => prepare_openai_compatible(
                config,
                shape,
                model,
                body,
                legacy_completion_chat_adapter,
                session_key,
            )?,
        }
    };
    apply_pi_identity(&mut prepared.headers);
    Ok(prepared)
}

pub(crate) fn apply_deployment_params(
    shape: ClientShape,
    body: &Json,
    params: &Json,
) -> Result<Json, String> {
    let mut output = body.clone();
    let Some(overrides) = params.as_object() else {
        return Ok(output);
    };
    let image_shape = matches!(shape, ClientShape::ImageGeneration | ClientShape::ImageEdit);
    let preserve_caller_reasoning = if image_shape {
        explicit_image_thinking(body)
    } else {
        caller_reasoning_effort(body).is_some() || google_thinking_config(body).is_some()
    };
    let Json::Object(output_object) = &mut output else {
        return Err("request body must be an object".to_string());
    };
    for (key, value) in overrides {
        if image_shape && merge_image_thinking_default(output_object, body, key, value)? {
            continue;
        }
        if image_shape && body.get(key).is_some() {
            continue;
        }
        if retired_deployment_option(key) || caller_owned_response_option(shape, key) {
            continue;
        }
        // Output caps and thinking budgets are caller intent or provider
        // metadata, never deployment-injected defaults.
        if is_deployed_cap_key(key) {
            continue;
        }
        if matches!(
            key.as_str(),
            "headers"
                | "capabilities"
                | "generation_capabilities"
                | "defaults"
                | "default_reasoning_effort"
                | "reasoning_profile"
                | "model_card"
                | "routing_metadata"
                // System One model metadata describes the route; it is never
                // part of the question body sent upstream.
                | "systemone"
        ) {
            continue;
        }
        if key == "extra_body" {
            if let Some(extra) = value.as_object() {
                for (extra_key, extra_value) in extra {
                    if image_shape
                        && merge_image_thinking_default(
                            output_object,
                            body,
                            extra_key,
                            extra_value,
                        )?
                    {
                        continue;
                    }
                    if image_shape && body.get(extra_key).is_some() {
                        continue;
                    }
                    if retired_deployment_option(extra_key)
                        || caller_owned_response_option(shape, extra_key)
                        || extra_key == "reasoning_profile"
                    {
                        continue;
                    }
                    if is_deployed_cap_key(extra_key) {
                        continue;
                    }
                    if shape == ClientShape::OpenAiCompletion && extra_key == "reasoning_effort" {
                        continue;
                    }
                    if preserve_caller_reasoning && reasoning_key(extra_key) {
                        continue;
                    }
                    if let Some(value) = sanitize_deployed_reasoning(extra_key, extra_value) {
                        output_object.insert(extra_key.clone(), value);
                    }
                }
            }
            continue;
        }
        if shape == ClientShape::OpenAiCompletion && key == "reasoning_effort" {
            continue;
        }
        if preserve_caller_reasoning && reasoning_key(key) {
            continue;
        }
        if let Some(value) = sanitize_deployed_reasoning(key, value) {
            output_object.insert(key.clone(), value);
        }
    }
    if shape == ClientShape::OpenAiResponses {
        let reasoning_effort = output_object.remove("reasoning_effort");
        if !output_object.contains_key("reasoning")
            && let Some(reasoning_effort) = reasoning_effort
        {
            output_object.insert(
                "reasoning".to_string(),
                object([("effort", reasoning_effort)]),
            );
        }
    }
    Ok(output)
}

// The retired UI toggle had no provider billing implementation. Existing
// registry values are gateway metadata, never an upstream request parameter.
pub(crate) fn retired_deployment_option(key: &str) -> bool {
    if key != "allow_extra_credits" {
        return false;
    }
    crate::adapter_warnings::note(
        "Retired deployment option allow_extra_credits has no effect on account billing",
    );
    true
}

pub(crate) fn caller_owned_response_option(shape: ClientShape, key: &str) -> bool {
    shape == ClientShape::OpenAiResponses
        && matches!(
            key,
            "background" | "store" | "stream" | "previous_response_id"
        )
}

pub(crate) fn apply_deployment_headers(params: &Json, headers: &mut Vec<(String, String)>) {
    let Some(values) = params.get("headers").and_then(Json::as_object) else {
        return;
    };
    for (name, value) in values {
        if let Some(value) = value.as_str() {
            headers.push((name.clone(), value.to_string()));
        }
    }
}
