use super::*;

/// Batch JSON and the native JSON edge share the same structural contract.
pub(crate) fn validate_request_body(body: &[u8]) -> Result<(), String> {
    let value = Json::parse(body).map_err(|error| format!("invalid JSON: {error}"))?;
    validate_request(&value)
}

pub(crate) fn validate_request(value: &Json) -> Result<(), String> {
    validate_structure(value)?;
    assets::validate(value, None)
}

pub(super) fn validate_structure(value: &Json) -> Result<(), String> {
    let object = value
        .as_object()
        .ok_or("systemone body must be a JSON object")?;
    match object.get("state") {
        None => return Err("state is required".into()),
        Some(Json::String(text)) if text.trim().is_empty() => {
            return Err("state must not be empty".into());
        }
        Some(Json::String(_) | Json::Object(_) | Json::Array(_)) => {}
        Some(_) => return Err("state must be a string, object, or array".into()),
    }
    match object.get("model").and_then(Json::as_str) {
        None => return Err("model is required".into()),
        Some(model) if model.trim().is_empty() => return Err("model must not be empty".into()),
        Some(_) => {}
    }
    if object
        .get("stream")
        .is_some_and(|value| value.as_bool() != Some(false))
    {
        return Err("systemone answers are buffered; omit stream".into());
    }
    let questions = object
        .get("questions")
        .and_then(Json::as_object)
        .ok_or("questions must be an object naming each question")?;
    if questions.is_empty() {
        return Err("questions must name at least one question".into());
    }
    for (name, question) in questions {
        if name.trim().is_empty() {
            return Err("question names must not be empty".into());
        }
        validate_question(name, question)?;
    }
    if questions
        .values()
        .any(|question| question.get("type").and_then(Json::as_str) == Some(BOX))
        && !value
            .get("assets")
            .and_then(Json::as_object)
            .is_some_and(|assets| !assets.is_empty())
    {
        return Err("box questions require an image in assets".into());
    }
    Ok(())
}

fn structured(value: &Json, nullable: bool) -> bool {
    matches!(value, Json::String(_) | Json::Object(_) | Json::Array(_))
        || (nullable && matches!(value, Json::Null))
}

fn validate_question(name: &str, question: &Json) -> Result<(), String> {
    let object = question
        .as_object()
        .ok_or_else(|| format!("question {name} must be a JSON object"))?;
    if object
        .get("instructions")
        .is_some_and(|value| !structured(value, true))
    {
        return Err(format!(
            "question {name} instructions must be a string, object, array, or null"
        ));
    }
    let kind = object.get("type").and_then(Json::as_str).ok_or_else(|| {
        format!("question {name} needs a type of {NOUL}, {CHOICE}, {SCORE}, or {BOX}")
    })?;
    let criteria = object.get("criteria");
    match kind {
        NOUL => {
            if let Some(criteria) = criteria.filter(|value| !matches!(value, Json::Null)) {
                let criteria = criteria.as_object().ok_or_else(|| {
                    format!("question {name} ({NOUL}) criteria must be an object")
                })?;
                for key in ["true", "false"] {
                    if criteria
                        .get(key)
                        .is_some_and(|value| !structured(value, true))
                    {
                        return Err(format!(
                            "question {name} criteria.{key} must be structured text or null"
                        ));
                    }
                }
            }
        }
        CHOICE => {
            let criteria = criteria.and_then(Json::as_object).ok_or_else(|| {
                format!("question {name} ({CHOICE}) criteria must name each choice")
            })?;
            if !(1..=255).contains(&criteria.len())
                || criteria.values().any(|value| !structured(value, true))
            {
                return Err(format!(
                    "question {name} ({CHOICE}) criteria must name 1..255 structured choices"
                ));
            }
        }
        SCORE => {
            let levels = criteria.and_then(Json::as_array).ok_or_else(|| {
                format!("question {name} ({SCORE}) criteria must list the ordered levels")
            })?;
            if !(1..=10).contains(&levels.len())
                || levels.iter().any(|value| !structured(value, false))
            {
                return Err(format!(
                    "question {name} ({SCORE}) criteria must list 1..10 structured levels"
                ));
            }
        }
        BOX if criteria.is_some() => {
            return Err(format!("question {name} ({BOX}) takes no criteria"));
        }
        BOX => {}
        other => {
            return Err(format!(
                "question {name} has type {other}; expected {NOUL}, {CHOICE}, {SCORE}, or {BOX}"
            ));
        }
    }
    Ok(())
}
