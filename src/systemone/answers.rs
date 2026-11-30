use super::*;

/// Inspect the effective JSON question set even when the upload is multipart.
pub(crate) fn response_is_complete(prepared: &PreparedRequest, response: &CurlResponse) -> bool {
    let checked = (|| {
        let request = transport::prepared_json(prepared)?;
        let body = Json::parse(&response.body)
            .map_err(|error| format!("invalid response JSON: {error}"))?;
        validate_answers(&request, &body)?;
        if body
            .get("model")
            .and_then(Json::as_str)
            .is_none_or(|model| model.is_empty())
        {
            return Err("answer body has no model identifier".into());
        }
        let usage = body.get("usage").ok_or("answer body has no usage")?;
        for field in ["input_tokens", "output_tokens"] {
            if usage.get(field).and_then(Json::as_u64).is_none() {
                return Err(format!("answer body has no integer usage.{field}"));
            }
        }
        Ok(())
    })();
    if let Err(reason) = checked {
        eprintln!("systemone answer defect: {reason}");
        return false;
    }
    true
}

pub(crate) fn validate_answers(request: &Json, body: &Json) -> Result<(), String> {
    let questions = request
        .get("questions")
        .and_then(Json::as_object)
        .ok_or("systemone request has no questions object")?;
    let answers = body
        .get("answers")
        .and_then(Json::as_object)
        .ok_or("answer body has no answers object")?;
    for (name, question) in questions {
        let answer = answers
            .get(name)
            .ok_or_else(|| format!("answer {name} is missing from the answer body"))?;
        let kind = question.get("type").and_then(Json::as_str).unwrap_or("");
        let answered = answer.get("type").and_then(Json::as_str).unwrap_or("");
        if answered != kind {
            return Err(format!(
                "answer {name} has type {answered}; question {name} is {kind}"
            ));
        }
        match kind {
            NOUL => {
                probability(answer, name, NOUL)?;
            }
            CHOICE => {
                let criteria = question
                    .get("criteria")
                    .and_then(Json::as_object)
                    .ok_or_else(|| format!("question {name} has no choices"))?;
                let choice = answer
                    .get("choice")
                    .and_then(Json::as_str)
                    .ok_or_else(|| format!("answer {name} ({CHOICE}) has no choice"))?;
                if !criteria.contains_key(choice) {
                    return Err(format!(
                        "answer {name} chose {choice}, which question {name} did not offer"
                    ));
                }
                probability(answer, name, "confidence")?;
                probability_map(answer, name, criteria.keys().map(String::as_str))?;
            }
            SCORE => {
                let levels = question
                    .get("criteria")
                    .and_then(Json::as_array)
                    .ok_or_else(|| format!("question {name} has no score levels"))?;
                let score = answer
                    .get("score")
                    .and_then(Json::as_f64)
                    .ok_or_else(|| format!("answer {name} ({SCORE}) has no score"))?;
                if !(0.0..=levels.len().saturating_sub(1) as f64).contains(&score) {
                    return Err(format!(
                        "answer {name} scored {score}, outside the {} levels question {name} listed",
                        levels.len()
                    ));
                }
                probability(answer, name, "confidence")?;
                let keys = (0..levels.len())
                    .map(|level| level.to_string())
                    .collect::<Vec<_>>();
                probability_map(answer, name, keys.iter().map(String::as_str))?;
            }
            BOX => validate_box(answer, name)?,
            other => return Err(format!("answer {name} has unsupported type {other}")),
        }
    }
    for name in answers.keys() {
        if !questions.contains_key(name) {
            return Err(format!(
                "answer body carries {name}, which the request did not ask"
            ));
        }
    }
    Ok(())
}

fn probability(answer: &Json, name: &str, field: &str) -> Result<f64, String> {
    let value = answer
        .get(field)
        .and_then(Json::as_f64)
        .ok_or_else(|| format!("answer {name} is missing numeric {field}"))?;
    if !(0.0..=1.0).contains(&value) {
        return Err(format!(
            "answer {name} reports {field}={value}, outside 0..1"
        ));
    }
    Ok(value)
}

fn validate_box(answer: &Json, name: &str) -> Result<(), String> {
    let edges = answer
        .get("box")
        .filter(|edges| edges.as_object().is_some())
        .ok_or_else(|| format!("answer {name} ({BOX}) has no box object"))?;
    let top = probability(edges, name, "top")?;
    let bottom = probability(edges, name, "bottom")?;
    let left = probability(edges, name, "left")?;
    let right = probability(edges, name, "right")?;
    if top >= bottom || left >= right {
        return Err(format!(
            "answer {name} box requires top < bottom and left < right"
        ));
    }
    // OpenAPI 0.2.0 explicitly permits null; it is not a missing probability.
    if answer.get("confidence") != Some(&Json::Null) {
        probability(answer, name, "confidence")?;
    }
    Ok(())
}

fn probability_map<'a>(
    answer: &Json,
    name: &str,
    expected: impl Iterator<Item = &'a str>,
) -> Result<(), String> {
    let probabilities = answer
        .get("probabilities")
        .ok_or_else(|| format!("answer {name} is missing probabilities"))?;
    let entries = probabilities
        .as_object()
        .ok_or_else(|| format!("answer {name} probabilities must be an object"))?;
    let expected = expected.collect::<Vec<_>>();
    if entries.len() != expected.len() {
        return Err(format!(
            "answer {name} probabilities do not match the requested criteria"
        ));
    }
    for key in expected {
        probability(probabilities, name, key)?;
    }
    Ok(())
}
