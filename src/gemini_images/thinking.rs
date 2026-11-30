use super::*;

pub(super) fn config(model: contract::Model, body: &Json) -> Result<Option<Json>, String> {
    let native = body.get("thinking");
    let google = google_config(body)?;
    if native.is_some() && google.is_some() {
        return Err("use one Gemini image thinking object, not thinking and extra_body.google.thinking_config".into());
    }
    let mut thinking = Json::object();
    if let Some(config) = native.or(google) {
        for (key, value) in config
            .as_object()
            .ok_or("Gemini thinking must be an object")?
        {
            let (key, value) = match key.as_str() {
                "thinkingLevel" | "thinking_level" => ("thinkingLevel", level(model, value)?),
                "includeThoughts" | "include_thoughts" => (
                    "includeThoughts",
                    Json::Bool(
                        value
                            .as_bool()
                            .ok_or("Gemini includeThoughts must be a boolean")?,
                    ),
                ),
                _ => return Err(format!("unsupported Gemini model thinking field: {key}")),
            };
            if let Some(previous) = thinking.insert(key.into(), value.clone())
                && previous != value
            {
                return Err(format!("conflicting Gemini thinking aliases for {key}"));
            }
        }
    }
    if let Some(effort) = body.get("reasoning_effort") {
        let effort = level(model, effort)?;
        if let Some(native) = thinking.get("thinkingLevel")
            && native != &effort
        {
            return Err("conflicting Gemini image thinking level and reasoning_effort".into());
        }
        // The dispatcher historically inserted both equal aliases. Accept
        // agreement, never silently choose one when they disagree.
        thinking.insert("thinkingLevel".into(), effort);
    }
    Ok((!thinking.is_empty()).then_some(Json::Object(thinking)))
}

fn level(model: contract::Model, value: &Json) -> Result<Json, String> {
    let level = value
        .as_str()
        .ok_or("Gemini thinking level must be a string")?;
    if !model
        .levels()
        .contains(&level.to_ascii_lowercase().as_str())
    {
        return Err(format!("unsupported Gemini model thinking level: {level}"));
    }
    Ok(Json::string(level.to_ascii_uppercase()))
}

fn google_config(body: &Json) -> Result<Option<&Json>, String> {
    let Some(extra) = body.get("extra_body") else {
        return Ok(None);
    };
    let extra = extra
        .as_object()
        .ok_or("Gemini extra_body must be an object")?;
    for key in extra.keys() {
        if key != "google" {
            return Err(format!("unsupported Gemini image extra_body field: {key}"));
        }
    }
    let Some(google) = extra.get("google") else {
        return Ok(None);
    };
    let google = google
        .as_object()
        .ok_or("Gemini extra_body.google must be an object")?;
    for key in google.keys() {
        if key != "thinking_config" {
            return Err(format!(
                "unsupported Gemini image extra_body.google field: {key}"
            ));
        }
    }
    Ok(google.get("thinking_config"))
}
