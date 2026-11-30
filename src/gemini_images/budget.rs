//! Explicit input-budget preflight on the selected native Gemini image request.
use super::*;

pub(crate) fn check(prepared: &PreparedRequest, body: Option<&Json>) -> Result<(), HttpResponse> {
    let Some(limit) = body.and_then(|b| b.get("max_input_tokens")) else {
        return Ok(());
    };
    if prepared.provider_shape != "gemini-image" {
        return Err(HttpResponse::error(
            400,
            "max_input_tokens requires the native Gemini image adapter",
        ));
    }
    let limit = limit
        .as_u64()
        .filter(|n| (1..=131072).contains(n))
        .ok_or_else(|| {
            HttpResponse::error(400, "max_input_tokens must be an integer from 1 to 131072")
        })?;
    let parsed = Json::parse(&prepared.body)
        .map_err(|_| HttpResponse::error(500, "prepared Gemini request is invalid JSON"))?;
    let contents = parsed
        .get("contents")
        .ok_or_else(|| HttpResponse::error(500, "prepared Gemini request has no contents"))?;
    let base = prepared
        .url
        .strip_suffix(":generateContent")
        .ok_or_else(|| {
            HttpResponse::error(500, "prepared Gemini request has an unexpected endpoint")
        })?;
    let counted = upstream_http::request(
        "POST",
        &format!("{base}:countTokens"),
        &prepared.headers,
        object([("contents", contents.clone())]).encode().as_bytes(),
        20_000,
        5_000,
        upstream_http::Limits::default(),
    )
    .map_err(|_| {
        HttpResponse::error(
            502,
            "Gemini input token count could not be confirmed; no generation submitted",
        )
    })?;
    if !(200..300).contains(&counted.status) {
        return Err(HttpResponse::error(
            502,
            format!(
                "Gemini token count HTTP {}; no generation submitted",
                counted.status
            ),
        ));
    }
    let count = Json::parse(&counted.body)
        .ok()
        .and_then(|v| v.get("totalTokens").and_then(Json::as_u64))
        .ok_or_else(|| {
            HttpResponse::error(
                502,
                "Gemini token count response is invalid; no generation submitted",
            )
        })?;
    if count > limit {
        return Err(HttpResponse::error(
            400,
            format!(
                "input_token_budget_exceeded: {count} tokens exceeds selected limit {limit}; no generation submitted"
            ),
        ));
    }
    Ok(())
}
