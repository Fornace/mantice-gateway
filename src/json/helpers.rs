use crate::*;

pub fn object(entries: impl IntoIterator<Item = (impl Into<String>, Json)>) -> Json {
    Json::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

pub fn json_u64_any(value: &Json, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|key| value.get(key).and_then(Json::as_u64))
}

pub fn json_nonnegative_f64(value: &Json, keys: &[&str], default: f64) -> Result<f64, String> {
    let Some((key, parsed)) = keys
        .iter()
        .find_map(|key| value.get(key).map(|value| (*key, value.as_f64())))
    else {
        return Ok(default);
    };
    let parsed = parsed.ok_or_else(|| format!("{key} must be a number"))?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(format!("{key} must be a finite non-negative number"));
    }
    Ok(parsed)
}

pub fn required_json_string(value: &Json, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Json::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("{key} is required"))
}
