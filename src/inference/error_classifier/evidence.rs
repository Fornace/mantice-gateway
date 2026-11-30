//! Only bounded structured error fields, never a recursive arbitrary-body dump.
use super::*;

pub(super) fn extract(state: &AppState, body: &[u8]) -> Option<String> {
    if body.len() > 8_192 {
        return None;
    }
    let value = Json::parse(body).ok()?;
    let error = value.get("error").unwrap_or(&value);
    let message = error.get("message")?.as_str()?;
    if message.is_empty() || message.len() > 2_048 {
        return None;
    }
    let mut fields = BTreeMap::new();
    for key in ["code", "type", "param", "message"] {
        if let Some(value) = error.get(key) {
            match value {
                Json::String(text) if text.len() <= 2_048 => {
                    fields.insert(key.to_string(), value.clone());
                }
                Json::Number(_) | Json::Null => {
                    fields.insert(key.to_string(), value.clone());
                }
                _ => return None,
            }
        }
    }
    // Exact authoritative auth codes must not become an inferred capability miss.
    for key in ["code", "type"] {
        if matches!(
            fields.get(key).and_then(Json::as_str),
            Some(
                "authentication_error"
                    | "invalid_api_key"
                    | "permission_error"
                    | "insufficient_quota"
            )
        ) {
            return None;
        }
    }
    let mut encoded = Json::Object(fields).encode();
    let routing = state.routing.read().ok()?;
    for provider in &routing.providers {
        redact(&provider.credential, &mut encoded);
        for key in [
            "api_key",
            "token",
            "access_token",
            "value",
            "secret_access_key",
            "session_token",
            "client_secret",
        ] {
            if let Some(secret) = credential_string(&provider.credential, key) {
                redact(&Json::string(secret), &mut encoded);
            }
        }
    }
    (encoded.len() <= 3_072).then_some(encoded)
}

fn redact(value: &Json, text: &mut String) {
    match value {
        Json::String(secret) if !secret.is_empty() => {
            // Redact the JSON-escaped form as well as plain text. No key logging.
            let escaped = Json::string(secret).encode();
            *text = text.replace(&escaped[1..escaped.len() - 1], "[credential redacted]");
        }
        Json::Object(fields) => fields.values().for_each(|value| redact(value, text)),
        Json::Array(values) => values.iter().for_each(|value| redact(value, text)),
        _ => {}
    }
}
