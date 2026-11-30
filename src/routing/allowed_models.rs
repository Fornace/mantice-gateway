use crate::*;

pub(crate) fn allowed_models_from_value(value: Option<&Json>) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| "allowed_models must be an array of model names".to_string())?;
    let mut models = Vec::new();
    for value in values {
        let model = value
            .as_str()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .ok_or_else(|| "allowed_models must contain non-empty strings".to_string())?;
        if !models.iter().any(|known| known == model) {
            models.push(model.to_string());
        }
    }
    Ok(models)
}

pub(crate) fn parse_allowed_models(encoded: &str) -> Result<Vec<String>, String> {
    let value = Json::parse(encoded.as_bytes())?;
    allowed_models_from_value(Some(&value))
}

pub(crate) fn allowed_models_json(models: &[String]) -> String {
    Json::Array(models.iter().cloned().map(Json::String).collect()).encode()
}
