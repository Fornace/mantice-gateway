use crate::*;
pub(crate) fn builtin_model_card(model: &str) -> Json {
    let lowercase = model.to_ascii_lowercase();
    let model = normalize_family(&lowercase);
    let (input, output, _default_output, reasoning, sampling, vision) =
        builtin_model_profile(model);
    object([
        ("source", Json::string("builtin-family")),
        (
            "limits",
            object([
                ("max_input_tokens", Json::number(input)),
                ("max_output_tokens", Json::number(output)),
            ]),
        ),
        (
            "capabilities",
            object([
                ("streaming", Json::Bool(true)),
                ("tools", Json::Bool(true)),
                ("structured_output", Json::Bool(true)),
                ("vision", Json::Bool(vision)),
                ("reasoning", Json::Bool(reasoning)),
                ("sampling", Json::Bool(sampling)),
                ("developer_role", Json::Bool(supports_developer_role(model))),
            ]),
        ),
        ("reasoning", reasoning_profile(model)),
        (
            "parameter_mapping",
            object([
                (
                    "max_output_tokens",
                    Json::string(
                        if model == "k3"
                            || model.starts_with("kimi-k3")
                            || model.starts_with("gpt-6")
                            || model.starts_with("gpt-5")
                            || model.starts_with("o1")
                            || model.starts_with("o3")
                            || model.starts_with("o4")
                        {
                            "max_completion_tokens"
                        } else {
                            "max_tokens"
                        },
                    ),
                ),
                (
                    "reasoning_effort",
                    Json::string(
                        if model == "k3"
                            || model.starts_with("kimi-k3")
                            || model.starts_with("deepseek-v4")
                        {
                            "reasoning_effort"
                        } else {
                            "reasoning.effort for Responses"
                        },
                    ),
                ),
                (
                    "reasoning_toggle",
                    Json::string(
                        if model.starts_with("deepseek-v4")
                            || model.starts_with("qwen3.6")
                            || model.starts_with("qwen3.7-plus")
                        {
                            "enable_thinking"
                        } else {
                            "provider-specific"
                        },
                    ),
                ),
            ]),
        ),
    ])
}

pub(crate) fn effective_model_card(params: &Json, model: &str) -> Json {
    let mut card = configured_model_card(params)
        .or_else(|| inventory_card(model))
        .unwrap_or_else(|| builtin_model_card(model));
    // A retained inventory may have limits but no known reasoning contract.
    // Fill only that unknown profile from the current explicit family contract.
    let mode = card
        .get("reasoning")
        .and_then(|p| p.get("mode"))
        .and_then(Json::as_str);
    let known = reasoning_profile(model);
    if matches!(mode, None | Some("unknown"))
        && known.get("mode").and_then(Json::as_str) != Some("unknown")
        && let Json::Object(fields) = &mut card
    {
        fields.insert("reasoning".into(), known);
    }
    card
}

pub(crate) fn card_limit(card: &Json, key: &str) -> Option<u64> {
    card.get("limits")
        .and_then(|limits| limits.get(key))
        .and_then(Json::as_u64)
        .filter(|limit| *limit > 0)
}

pub(crate) fn insert_missing(
    output: &mut Json,
    values: Option<&std::collections::BTreeMap<String, Json>>,
) {
    let Some(values) = values else {
        return;
    };
    let preserve_google_reasoning = google_thinking_config(output).is_some();
    let Json::Object(output) = output else {
        return;
    };
    for (key, value) in values {
        // Token caps and thinking budgets are never default-injected; model
        // cards keep advertising them as limits metadata only. Reasoning
        // defaults keep their type/level members.
        if is_deployed_cap_key(key)
            || output.contains_key(key)
            || (preserve_google_reasoning && reasoning_key(key))
        {
            continue;
        }
        if let Some(value) = sanitize_deployed_reasoning(key, value) {
            output.insert(key.clone(), value);
        }
    }
}

pub(crate) fn apply_model_card_defaults(
    shape: ClientShape,
    body: &mut Json,
    params: &Json,
    model: &str,
) {
    if !matches!(
        shape,
        ClientShape::OpenAiChat
            | ClientShape::OpenAiCompletion
            | ClientShape::OpenAiResponses
            | ClientShape::Anthropic
    ) {
        return;
    }
    insert_missing(body, params.get("defaults").and_then(Json::as_object));
    let card = effective_model_card(params, model);
    insert_missing(body, card.get("defaults").and_then(Json::as_object));
}

/// Sampling knobs that models without sampling support (the GPT-5 / o-series reasoning
/// models) reject with a 400. See `strip_unsupported_sampling`.
pub(crate) const SAMPLING_PARAMS: [&str; 5] = [
    "temperature",
    "top_p",
    "top_k",
    "frequency_penalty",
    "presence_penalty",
];

/// Force-drop sampling params the target model cannot accept, driven by the model card's
/// `sampling` capability. This is a proactive forced overwrite: simpler and more robust
/// than passing the caller's value through and reactively failing over on the resulting
/// 400. Models whose card reports `sampling: true` (the default) are left untouched.
pub(crate) fn strip_unsupported_sampling(body: &mut Json, params: &Json, model: &str) {
    let card = effective_model_card(params, model);
    let lowercase = model.to_ascii_lowercase();
    let family = normalize_family(&lowercase);
    // These current models deprecated sampling, even when retained deployment
    // cards advertise older capabilities or contain only limits.
    // Claude Haiku 5.5 migration guide and Gemini 3.8 API changes, 2026-10-10.
    if family.starts_with("claude-haiku-5-5")
        || family.starts_with("claude-fable-5")
        || family.starts_with("gemini-3.8-flash")
        || family.starts_with("gemini-4-")
        || family.starts_with("gemini-helium")
    {
        if let Json::Object(values) = body {
            for key in ["temperature", "top_p", "top_k"] {
                values.remove(key);
            }
        }
        return;
    }
    let sampling_supported = card
        .get("capabilities")
        .and_then(|capabilities| capabilities.get("sampling"))
        .and_then(Json::as_bool)
        .unwrap_or(true);
    if sampling_supported {
        return;
    }
    if let Json::Object(values) = body {
        for key in SAMPLING_PARAMS {
            values.remove(key);
        }
    }
}

/// Only GPT-5.x / o-series chat models accept OpenAI's 2024-12 'developer' role.
/// Everything else (GLM, Kimi k3, DeepSeek, Qwen, Gemini...) answers 400
/// "role 'developer' is not allowed" / "Incorrect role information". Clients that
/// follow the new convention (pi) then fail intermittently depending on which
/// upstream serves the request. Rewrite 'developer' to 'system' up front unless
/// the effective model card reports developer_role capability true.
pub(crate) fn rewrite_unsupported_roles(body: &mut Json, params: &Json, model: &str) {
    let card = effective_model_card(params, model);
    let developer_role_supported = card
        .get("capabilities")
        .and_then(|capabilities| capabilities.get("developer_role"))
        .and_then(Json::as_bool)
        .unwrap_or(false);
    if developer_role_supported {
        return;
    }
    let Some(messages) = body.get_mut("messages") else {
        return;
    };
    let Json::Array(items) = messages else {
        return;
    };
    for message in items {
        let Json::Object(fields) = message else {
            continue;
        };
        let Some(role) = fields.get_mut("role") else {
            continue;
        };
        if role.as_str() == Some("developer") {
            *role = Json::string("system");
        }
    }
}

fn supports_developer_role(model: &str) -> bool {
    let lowercase = model.to_ascii_lowercase();
    let model = normalize_family(&lowercase);
    model.starts_with("gpt-6")
        || model.starts_with("gpt-5")
        || model.starts_with("o1")
        || model.starts_with("o3")
        || model.starts_with("o4")
        || model.starts_with("codex")
}

pub(crate) fn configured_reasoning(params: &Json, card: &Json) -> Json {
    let policy_effort = params
        .get("reasoning_effort")
        .or_else(|| params.get("default_reasoning_effort"))
        .cloned();
    let policy_toggle = params
        .get("enable_thinking")
        .cloned()
        .or_else(|| {
            params
                .get("extra_body")
                .and_then(|body| body.get("enable_thinking"))
                .cloned()
        })
        .or_else(|| {
            params
                .get("thinking")
                .and_then(|thinking| thinking.get("type"))
                .and_then(Json::as_str)
                .map(|value| Json::Bool(value != "disabled"))
        })
        .or_else(|| {
            params
                .get("extra_body")
                .and_then(|body| body.get("thinking"))
                .and_then(|thinking| thinking.get("type"))
                .and_then(Json::as_str)
                .map(|value| Json::Bool(value != "disabled"))
        });
    object([
        (
            "enabled",
            policy_toggle
                .or_else(|| {
                    card.get("reasoning")
                        .and_then(|value| value.get("default_enabled"))
                        .cloned()
                })
                .unwrap_or(Json::Null),
        ),
        (
            "effort",
            policy_effort
                .or_else(|| {
                    card.get("reasoning")
                        .and_then(|value| value.get("default_effort"))
                        .cloned()
                })
                .unwrap_or(Json::Null),
        ),
    ])
}

pub(crate) fn model_cards_response(state: &AppState) -> Json {
    let routing = state.routing.read().expect("routing lock");
    let cards = routing
        .deployments
        .iter()
        .map(|deployment| {
            let card = provider_model_card(
                &deployment.params,
                &deployment.provider_id,
                &deployment.upstream_model,
            );
            object([
                ("provider_id", Json::string(&deployment.provider_id)),
                ("deployment_id", Json::string(&deployment.id)),
                ("model_group", Json::string(&deployment.model_group)),
                ("upstream_model", Json::string(&deployment.upstream_model)),
                (
                    "configured_reasoning",
                    configured_reasoning(&deployment.params, &card),
                ),
                ("card", card),
            ])
        })
        .collect();
    object([("data", Json::Array(cards))])
}
