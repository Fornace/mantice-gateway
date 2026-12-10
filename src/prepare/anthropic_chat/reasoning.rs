//! Claude 5.5 controls stay native. No legacy thinking budgets are invented.
use crate::*;

fn native_effort_model(model: &str) -> bool {
    matches!(
        model,
        "claude-haiku-5-5"
            | "claude-opus-5-5"
            | "claude-sonnet-5-5"
            | "claude-fable-5"
            | "claude-fable-5-1"
            | "claude-fable-5-2"
    )
}

/// Avoid the generic toggle rewrite (which emits unsupported "enabled").
/// A pinned deployment effort still overrides every caller reasoning control.
/// Otherwise preserve explicit controls and leave implicit provider defaults alone.
pub(crate) fn apply_route_policy(body: &mut Json, params: &Json, model: &str) -> bool {
    if !native_effort_model(model) {
        return false;
    }
    let explicit = [
        "reasoning_effort",
        "reasoning",
        "thinking",
        "enable_thinking",
    ]
    .iter()
    .any(|key| body.get(key).is_some())
        || body
            .get("output_config")
            .and_then(|v| v.get("effort"))
            .is_some();
    // Other Claude models keep the existing route/card default selection.
    if model != "claude-haiku-5-5" && !explicit {
        return false;
    }
    let effort = configured_reasoning_effort(params).or_else(|| {
        if explicit {
            None
        } else {
            params
                .get("default_reasoning_effort")
                .and_then(Json::as_str)
                .map(str::to_string)
        }
    });
    let Some(effort) = effort else { return true };
    if let Json::Object(fields) = body {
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
        fields.insert("reasoning_effort".into(), Json::string(effort));
    }
    true
}

fn effort(value: &Json) -> Result<&'static str, String> {
    let value = value.as_str().ok_or("reasoning effort must be a string")?;
    match value.to_ascii_lowercase().as_str() {
        "low" => Ok("low"),
        "medium" => Ok("medium"),
        "high" => Ok("high"),
        "xhigh" => Ok("xhigh"),
        "max" => Ok("max"),
        "off" | "none" | "disabled" | "false" => Ok("none"),
        _ => Err(format!("unsupported Claude reasoning effort {value}")),
    }
}

pub(super) fn apply_controls(
    model: &str,
    body: &Json,
    wire: &mut BTreeMap<String, Json>,
) -> Result<(), String> {
    for key in ["thinking", "output_config"] {
        if let Some(value) = body.get(key) {
            if value.as_object().is_none() {
                return Err(format!("{key} must be an object"));
            }
            wire.insert(key.into(), value.clone());
        }
    }
    // Older models retain their existing effort behavior. Explicit native
    // objects above are passed through, never converted to budgeted thinking.
    if !native_effort_model(model) {
        return Ok(());
    }
    let mut requested = None;
    let nested = body
        .get("reasoning")
        .map(|reasoning| reasoning.get("effort").ok_or("reasoning requires effort"))
        .transpose()?;
    for value in [body.get("reasoning_effort"), nested].into_iter().flatten() {
        let level = effort(value)?;
        if requested.is_some_and(|previous| previous != level) {
            return Err("conflicting reasoning effort controls".into());
        }
        requested = Some(level);
    }
    let mut thinking = body
        .get("thinking")
        .map(|value| {
            value
                .get("type")
                .and_then(Json::as_str)
                .ok_or("thinking requires type")
        })
        .transpose()?;
    if body
        .get("thinking")
        .and_then(|v| v.get("budget_tokens"))
        .is_some()
    {
        return Err(format!("{model} does not support thinking.budget_tokens"));
    }
    if let Some(value) = body.get("enable_thinking") {
        let kind = if value.as_bool().ok_or("enable_thinking must be a boolean")? {
            "adaptive"
        } else {
            "disabled"
        };
        if thinking.is_some_and(|previous| previous != kind) {
            return Err("conflicting thinking controls".into());
        }
        thinking = Some(kind);
        wire.entry("thinking".into())
            .or_insert_with(|| object([("type", Json::string(kind))]));
    }
    if requested == Some("none") {
        if thinking.is_some_and(|kind| kind != "disabled") {
            return Err("reasoning off conflicts with thinking type".into());
        }
        thinking = Some("disabled");
        wire.entry("thinking".into())
            .or_insert_with(|| object([("type", Json::string("disabled"))]));
    }
    if let Some(kind) = thinking {
        let valid = kind == "adaptive"
            || (kind == "disabled" && model == "claude-haiku-5-5")
            || (kind == "between_tools" && model == "claude-sonnet-5-5");
        if !valid {
            return Err(format!("{model} does not support thinking.type {kind}"));
        }
    }
    let mut output = body
        .get("output_config")
        .and_then(Json::as_object)
        .cloned()
        .unwrap_or_default();
    let native = output.get("effort").map(effort).transpose()?;
    if native == Some("none") {
        return Err("output_config.effort must be low, medium, high, xhigh or max".into());
    }
    let requested = requested.filter(|level| *level != "none");
    if let (Some(requested), Some(native)) = (requested, native)
        && requested != native
    {
        return Err("reasoning effort conflicts with output_config.effort".into());
    }
    let level = requested
        .or(native)
        .or_else(|| matches!(thinking, Some("disabled" | "between_tools")).then_some("low"));
    if matches!(thinking, Some("disabled" | "between_tools"))
        && matches!(level, Some("xhigh" | "max"))
    {
        return Err("disabled/between_tools thinking requires effort high or below".into());
    }
    if let Some(level) = level {
        output.insert("effort".into(), Json::string(level));
        wire.insert("output_config".into(), Json::Object(output));
    }
    Ok(())
}
