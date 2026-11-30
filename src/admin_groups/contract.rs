use super::*;

const GROUP_FIELDS: &[&str] = &[
    "id",
    "name",
    "description",
    "allowed_models",
    "max_budget_usd",
    "budget_window_seconds",
    "request_limit",
    "reset_window",
];

pub(super) fn validate_fields(value: &Json, create: bool) -> Result<(), String> {
    let fields = match value {
        Json::Object(fields) if create || !fields.is_empty() => fields,
        Json::Object(_) => return Err("at least one group field is required".to_string()),
        _ => return Err("group body must be an object".to_string()),
    };
    if let Some(field) = fields.keys().find(|field| {
        !GROUP_FIELDS.contains(&field.as_str())
            || (create && field.as_str() == "reset_window")
            || (!create && field.as_str() == "id")
    }) {
        return Err(format!("unknown or immutable group field {field}"));
    }
    Ok(())
}

pub(super) fn description(value: &Json, default: &str) -> Result<String, String> {
    let result = match value.get("description") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| "description must be a string".to_string())?,
        None => default,
    };
    if result.chars().count() > 500 {
        return Err("description must be at most 500 characters".to_string());
    }
    Ok(result.trim().to_string())
}

pub(super) fn model_list(value: Option<&Json>) -> Result<Vec<String>, String> {
    let models = allowed_models_from_value(value)?;
    if models.len() > 256
        || models.iter().any(|model| {
            model.is_empty() || model.len() > 200 || model.chars().any(char::is_control)
        })
    {
        return Err(
            "allowed_models must contain at most 256 model names of 1 to 200 characters"
                .to_string(),
        );
    }
    Ok(models)
}

pub(super) fn u64_field(value: &Json, key: &str, default: u64) -> Result<u64, String> {
    let parsed = match value.get(key) {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| format!("{key} must be a non-negative integer"))?,
        None => default,
    };
    if parsed > i64::MAX as u64 {
        return Err(format!("{key} is outside the supported range"));
    }
    Ok(parsed)
}

pub(super) fn bool_field(value: &Json, key: &str, default: bool) -> Result<bool, String> {
    match value.get(key) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean")),
        None => Ok(default),
    }
}
