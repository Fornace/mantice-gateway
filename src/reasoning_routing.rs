use crate::*;

pub(crate) fn configured_reasoning_effort(params: &Json) -> Option<String> {
    params
        .get("reasoning_effort")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|effort| !effort.is_empty())
        .map(str::to_string)
}

pub fn disables_reasoning(effort: &str) -> bool {
    matches!(
        effort.to_ascii_lowercase().as_str(),
        "off" | "none" | "disabled" | "false"
    )
}

pub(crate) fn reasoning_key(key: &str) -> bool {
    matches!(
        key,
        "reasoning_effort" | "reasoning" | "thinking" | "enable_thinking"
    )
}

pub(crate) fn google_thinking_config(body: &Json) -> Option<&Json> {
    body.get("extra_body")?
        .get("google")?
        .get("thinking_config")
}

pub(crate) fn caller_reasoning_effort(body: &Json) -> Option<&str> {
    body.get("reasoning_effort")
        .and_then(Json::as_str)
        .or_else(|| body.get("reasoning")?.get("effort")?.as_str())
        .or_else(|| body.get("thinking")?.get("type")?.as_str())
        .or_else(|| body.get("output_config")?.get("effort")?.as_str())
        .or_else(|| {
            body.get("enable_thinking")?
                .as_bool()
                .map(|enabled| if enabled { "enabled" } else { "off" })
        })
}

fn profile(params: &Json, provider: &str, model: &str) -> Json {
    resolved_reasoning(params, provider, model)
}

fn normalized_effort(model: &str, effort: &str) -> String {
    let effort = effort.to_ascii_lowercase();
    if supports_gemini_xhigh(model) && effort == "max" {
        "xhigh".into()
    } else if !supports_gemini_xhigh(model)
        && (model.starts_with("gemini-3.")
            || model.starts_with("gemini-4")
            || matches!(model, "gemini-nano-banana-2.1" | "gemini-nano-banana-3"))
        && matches!(effort.as_str(), "max" | "xhigh")
    {
        "high".into()
    } else if disables_reasoning(&effort) {
        "none".into()
    } else {
        effort
    }
}

fn supports(card: &Json, effort: &str) -> Option<bool> {
    if card.get("mode").and_then(Json::as_str) == Some("unknown") {
        return None;
    }
    if disables_reasoning(effort) {
        // A declared toggle parameter is the provider's own statement that
        // thinking can be turned off; it outranks a contradictory `mode`
        // (a card claiming always_on while declaring thinking.type would
        // otherwise force the default effort onto callers that asked for
        // none and starve small output budgets, observed live on glm-5.3).
        if card
            .get("toggle_parameter")
            .and_then(Json::as_str)
            .is_some()
        {
            return Some(true);
        }
        if card.get("mode").and_then(Json::as_str) == Some("always_on") {
            return Some(false);
        }
    }
    card.get("efforts")
        .and_then(Json::as_array)
        .map(|levels| levels.iter().any(|level| level.as_str() == Some(effort)))
}

/// Select the teacher choice for the route actually serving this attempt.
pub(crate) fn apply_route_effort(body: &mut Json, deployment: &str) -> Result<(), String> {
    let Some(choices) = body.get("reasoning_effort_by_route").cloned() else {
        return Ok(());
    };
    let choices = choices
        .as_object()
        .ok_or("reasoning_effort_by_route must be an object")?;
    let choice = choices
        .get(deployment)
        .map(|value| value.as_str().ok_or("route effort must be a string"))
        .transpose()?;
    let Json::Object(fields) = body else {
        return Err("request must be an object".into());
    };
    fields.remove("reasoning_effort_by_route");
    for key in [
        "reasoning_effort",
        "reasoning",
        "thinking",
        "enable_thinking",
    ] {
        fields.remove(key);
    }
    if let Some(Json::Object(output)) = fields.get_mut("output_config") {
        output.remove("effort");
    }
    if let Some(choice) = choice {
        fields.insert("reasoning_effort".into(), Json::string(choice));
    }
    Ok(())
}

pub(crate) fn apply_route_reasoning(
    shape: ClientShape,
    body: &mut Json,
    params: &Json,
    group: &str,
    provider: &str,
    model: &str,
) {
    if prepare::anthropic_chat::reasoning::apply_route_policy(body, params, model) {
        return;
    }
    // Explicit transport-native Google controls belong to the caller. Leave
    // them intact; the selected transport validates conflicting controls.
    if google_thinking_config(body).is_some() {
        return;
    }
    let requested = caller_reasoning_effort(body).map(str::to_string);
    let card = profile(params, provider, model);
    let thinking_type = model.starts_with("glm-")
        || card.get("toggle_parameter").and_then(Json::as_str) == Some("thinking.type");
    let configured = configured_reasoning_effort(params);
    let native = configured
        .as_deref()
        .or_else(|| {
            params
                .get("default_reasoning_effort")
                .and_then(Json::as_str)
        })
        .or_else(|| card.get("default_effort").and_then(Json::as_str))
        .or_else(|| plugin::active_plugin().canonical_route_effort(group));
    // A deployment `reasoning_effort` is forced policy: it outranks any
    // caller request. Caller effort applies only on routes that pin none;
    // `default_reasoning_effort` and lower defaults fill requests that
    // carry no effort of their own.
    let Some(effort) = configured.as_deref().or(requested.as_deref()).or(native) else {
        return;
    };
    let mut effort = normalized_effort(model, effort);
    let unsupported = supports(&card, &effort) == Some(false)
        || (supports(&card, &effort).is_none() && disables_reasoning(&effort));
    if unsupported {
        // Unsupported control uses this route's declared native level. The
        // response describes the requested and prepared values separately.
        let fallback = native.map(|level| normalized_effort(model, level));
        effort = fallback
            .filter(|level| supports(&card, level) != Some(false))
            .or_else(|| {
                card.get("default_effort")
                    .and_then(Json::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();
    }
    let Json::Object(fields) = body else {
        return;
    };
    for key in [
        "reasoning_effort",
        "reasoning",
        "thinking",
        "enable_thinking",
    ] {
        fields.remove(key);
    }
    if effort.is_empty() {
        return;
    }
    if disables_reasoning(&effort) {
        if shape == ClientShape::OpenAiResponses {
            fields.insert(
                "reasoning".into(),
                object([("effort", Json::string("none"))]),
            );
        } else if thinking_type {
            fields.insert(
                "thinking".into(),
                object([("type", Json::string("disabled"))]),
            );
        } else if model.starts_with("qwen") || model.starts_with("deepseek") {
            fields.insert("enable_thinking".into(), Json::Bool(false));
        } else {
            fields.insert("reasoning_effort".into(), Json::string("none"));
        }
        return;
    }
    if card.get("effort_parameter").and_then(Json::as_str)
        == Some("generationConfig.thinkingConfig.thinkingLevel")
    {
        fields.insert(
            "thinking".into(),
            object([
                ("includeThoughts", Json::Bool(true)),
                ("thinkingLevel", Json::string(effort.to_ascii_uppercase())),
            ]),
        );
    }
    if shape == ClientShape::OpenAiResponses {
        fields.insert(
            "reasoning".into(),
            object([("effort", Json::string(&effort))]),
        );
    } else {
        fields.insert("reasoning_effort".into(), Json::string(&effort));
    }
    if thinking_type {
        fields.insert(
            "thinking".into(),
            object([("type", Json::string("enabled"))]),
        );
    } else if model.starts_with("qwen") || model.starts_with("deepseek") {
        fields.insert("enable_thinking".into(), Json::Bool(true));
    }
}

pub(crate) fn reasoning_catalog(routing: &RoutingRegistry, group: &str) -> Json {
    let groups = routing_group_chain(routing, group);
    let mut available: BTreeSet<String> = BTreeSet::new();
    let routes = routing
        .deployments
        .iter()
        .filter(|d| d.enabled && groups.iter().any(|(g, _)| g == &d.model_group))
        .map(|d| {
            let card = profile(&d.params, &d.provider_id, &d.upstream_model);
            let mut levels = card
                .get("efforts")
                .and_then(Json::as_array)
                .map(|levels| {
                    levels
                        .iter()
                        .filter_map(Json::as_str)
                        .map(str::to_string)
                        .collect::<BTreeSet<_>>()
                })
                .unwrap_or_default();
            if supports(&card, "none") == Some(true) {
                levels.insert("off".into());
            }
            available.extend(levels.iter().cloned());
            object([
                ("deployment_id", Json::string(&d.id)),
                ("upstream_model", Json::string(&d.upstream_model)),
                ("profile", card),
                (
                    "supported_levels",
                    Json::Array(levels.into_iter().map(Json::string).collect()),
                ),
            ])
        })
        .collect();
    object([
        ("routes", Json::Array(routes)),
        (
            "supported_levels",
            Json::Array(available.into_iter().map(Json::string).collect()),
        ),
        ("level_scope", Json::string("per_route")),
        ("unknown_is_supported", Json::Bool(false)),
    ])
}

pub(crate) fn reasoning_receipt(
    body: Option<&Json>,
    params: &Json,
    provider: &str,
    model: &str,
    prepared: &PreparedRequest,
    deployment: &str,
) -> Json {
    let requested = body.and_then(|body| {
        if let Some(choices) = body.get("reasoning_effort_by_route") {
            choices.get(deployment).and_then(Json::as_str)
        } else {
            caller_reasoning_effort(body)
        }
    });
    let parsed = match Json::parse(&prepared.body) {
        Ok(value) => value,
        Err(error) => {
            return object([
                (
                    "requested",
                    requested.map(Json::string).unwrap_or(Json::Null),
                ),
                ("prepared_effort", Json::Null),
                ("scope", Json::string("prepared_request")),
                ("unavailable_reason", Json::string(error)),
            ]);
        }
    };
    let wire = Some(parsed.get("request").unwrap_or(&parsed));
    let effective = wire
        .and_then(|v| {
            let thinking = v
                .get("thinking")
                .and_then(|v| v.get("type"))
                .and_then(Json::as_str);
            thinking
                .filter(|value| *value == "disabled")
                .or_else(|| v.get("output_config")?.get("effort")?.as_str())
                .or_else(|| caller_reasoning_effort(v))
                .or_else(|| google_thinking_config(v)?.get("thinking_level")?.as_str())
                .or_else(|| {
                    v.get("generationConfig")?
                        .get("thinkingConfig")?
                        .get("thinkingLevel")?
                        .as_str()
                })
        })
        .map(|level| {
            if prepared.provider_shape == "anthropic" && disables_reasoning(level) {
                "off".to_string()
            } else {
                level.to_ascii_lowercase()
            }
        });
    let card = profile(params, provider, model);
    let supported = requested.and_then(|r| supports(&card, &normalized_effort(model, r)));
    let pinned = configured_reasoning_effort(params)
        .map(Json::string)
        .unwrap_or(Json::Bool(false));
    object([
        (
            "requested",
            requested.map(Json::string).unwrap_or(Json::Null),
        ),
        (
            "prepared_effort",
            effective.map(Json::string).unwrap_or(Json::Null),
        ),
        (
            "prepared_thinking",
            wire.and_then(|v| v.get("thinking"))
                .cloned()
                .unwrap_or(Json::Null),
        ),
        (
            "prepared_output_config",
            // Output formats may contain large schemas; report only reasoning effort.
            wire.and_then(|v| v.get("output_config")?.get("effort"))
                .map(|effort| object([("effort", effort.clone())]))
                .unwrap_or(Json::Null),
        ),
        ("supported", supported.map(Json::Bool).unwrap_or(Json::Null)),
        ("route_pinned", pinned),
        ("scope", Json::string("prepared_request")),
    ])
}

#[cfg(test)]
mod tests;
