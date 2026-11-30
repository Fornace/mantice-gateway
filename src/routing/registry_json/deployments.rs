use crate::*;

pub(crate) fn deployment_from_json(value: &Json) -> Result<DeploymentConfig, String> {
    let input_cost_per_token = json_nonnegative_f64(
        value,
        &["input_cost_per_token", "input_price_per_token"],
        0.0,
    )?;
    let output_cost_per_token = json_nonnegative_f64(
        value,
        &["output_cost_per_token", "output_price_per_token"],
        0.0,
    )?;
    let cached_input_cost_per_token = json_nonnegative_f64(
        value,
        &[
            "cached_input_cost_per_token",
            "cached_input_price_per_token",
        ],
        0.0,
    )?;
    let priority = match value.get("priority") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| "priority must be a non-negative integer".to_string())?,
        None => 0,
    };
    let weight = match value.get("weight") {
        Some(value) => value
            .as_u64()
            .filter(|weight| *weight > 0)
            .ok_or_else(|| "weight must be a positive integer".to_string())?,
        None => 1,
    };
    Ok(DeploymentConfig {
        id: required_json_string(value, "id")?,
        provider_id: required_json_string(value, "provider_id")?,
        model_group: value
            .get("model_group")
            .or_else(|| value.get("group"))
            .and_then(Json::as_str)
            .map(str::to_string)
            .ok_or_else(|| "model_group is required".to_string())?,
        upstream_model: value
            .get("upstream_model")
            .or_else(|| value.get("model"))
            .and_then(Json::as_str)
            .map(str::to_string)
            .ok_or_else(|| "upstream_model is required".to_string())?,
        priority,
        weight,
        enabled: value.get("enabled").and_then(Json::as_bool).unwrap_or(true),
        input_cost_per_token,
        cached_input_cost_per_token,
        output_cost_per_token,
        batch_pricing: batch_prices(value)?,
        idle_hours: idle_hours(value)?,
        params: value
            .get("params")
            .or_else(|| value.get("request_overrides"))
            .cloned()
            .unwrap_or_else(|| Json::Object(Json::object())),
    })
}
pub fn deployment_to_json(deployment: &DeploymentConfig) -> Json {
    let mut value = object([
        ("id", Json::string(&deployment.id)),
        ("provider_id", Json::string(&deployment.provider_id)),
        ("model_group", Json::string(&deployment.model_group)),
        ("upstream_model", Json::string(&deployment.upstream_model)),
        ("priority", Json::number(deployment.priority)),
        ("weight", Json::number(deployment.weight)),
        ("enabled", Json::Bool(deployment.enabled)),
        (
            "input_cost_per_token",
            Json::number(deployment.input_cost_per_token),
        ),
        (
            "output_cost_per_token",
            Json::number(deployment.output_cost_per_token),
        ),
        ("params", deployment.params.clone()),
    ]);
    // Omitted while unset so the payload of an untouched registry stays
    // byte-compatible with the pre-field format: the blue/green handoff
    // proves slot equality by comparing routing payloads, and a defaulted
    // zero on every deployment would block the first deploy of this field.
    if deployment.cached_input_cost_per_token != 0.0
        && let Json::Object(fields) = &mut value
    {
        fields.insert(
            "cached_input_cost_per_token".to_string(),
            Json::number(deployment.cached_input_cost_per_token),
        );
    }
    if let Json::Object(fields) = &mut value {
        if let Some(prices) = deployment.batch_pricing {
            fields.insert(
                "batch_input_cost_per_token".into(),
                Json::number(prices.input),
            );
            fields.insert(
                "batch_cached_input_cost_per_token".into(),
                Json::number(prices.cached_input),
            );
            fields.insert(
                "batch_output_cost_per_token".into(),
                Json::number(prices.output),
            );
        }
        if let Some(idle) = &deployment.idle_hours {
            fields.insert(
                "idle_hours".into(),
                object([
                    ("start_hour_utc", Json::number(idle.start_hour_utc)),
                    ("end_hour_utc", Json::number(idle.end_hour_utc)),
                    ("input_cost_per_token", Json::number(idle.prices.input)),
                    (
                        "cached_input_cost_per_token",
                        Json::number(idle.prices.cached_input),
                    ),
                    ("output_cost_per_token", Json::number(idle.prices.output)),
                ]),
            );
        }
    }
    value
}

fn prices(value: &Json, names: [&str; 3]) -> Result<TokenPrices, String> {
    for key in names {
        if value.get(key).is_none() {
            return Err(format!("pricing field {key} required"));
        }
    }
    Ok(TokenPrices {
        input: json_nonnegative_f64(value, &[names[0]], 0.0)?,
        cached_input: json_nonnegative_f64(value, &[names[1]], 0.0)?,
        output: json_nonnegative_f64(value, &[names[2]], 0.0)?,
    })
}
fn batch_prices(value: &Json) -> Result<Option<TokenPrices>, String> {
    let names = [
        "batch_input_cost_per_token",
        "batch_cached_input_cost_per_token",
        "batch_output_cost_per_token",
    ];
    if names.iter().all(|key| value.get(key).is_none()) {
        return Ok(None);
    }
    prices(value, names).map(Some)
}
fn idle_hours(value: &Json) -> Result<Option<IdleHours>, String> {
    let Some(value) = value.get("idle_hours") else {
        return Ok(None);
    };
    let hour = |key: &str| {
        value
            .get(key)
            .and_then(Json::as_u64)
            .filter(|h| *h < 24)
            .ok_or_else(|| format!("{key} must be a UTC hour from 0 through 23"))
    };
    let start_hour_utc = hour("start_hour_utc")?;
    let end_hour_utc = hour("end_hour_utc")?;
    if start_hour_utc == end_hour_utc {
        return Err("idle hours must have distinct bounds".into());
    }
    Ok(Some(IdleHours {
        start_hour_utc,
        end_hour_utc,
        prices: prices(
            value,
            [
                "input_cost_per_token",
                "cached_input_cost_per_token",
                "output_cost_per_token",
            ],
        )?,
    }))
}
