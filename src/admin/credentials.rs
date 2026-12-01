//! Credential masking for the provider endpoints.
//!
//! The list endpoint echoes the credential JSON with secret leaf values replaced by
//! `CREDENTIAL_KEEP`, so the console can render an Edit form; env-var names are not
//! secret and pass through unchanged. Upsert merges any `CREDENTIAL_KEEP` leaf back
//! from the existing account, so an unchanged masked field never wipes a stored secret.

use crate::*;

pub(crate) const CREDENTIAL_KEEP: &str = "__mantice_keep__";

pub(crate) fn is_secret_credential_key(key: &str) -> bool {
    !key.ends_with("_env")
        && (key.contains("key")
            || key.contains("secret")
            || key.contains("token")
            || key.contains("password")
            || key == "value")
}

fn mask_value(value: &Json, secret: bool) -> Json {
    match value {
        Json::String(text) if secret && !text.is_empty() => Json::string(CREDENTIAL_KEEP),
        Json::Object(values) => Json::Object(
            values
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        mask_value(value, secret || is_secret_credential_key(key)),
                    )
                })
                .collect(),
        ),
        Json::Array(values) => Json::Array(
            values
                .iter()
                .map(|value| mask_value(value, secret))
                .collect(),
        ),
        _ => value.clone(),
    }
}

pub(crate) fn masked_provider_credential(credential: &Json) -> Json {
    mask_value(credential, false)
}

pub(crate) fn generic_credential_editable(config: &ProviderConfig) -> bool {
    // apply_provider_auth treats `anthropic_key_env` as `anthropic_key` with
    // an env-resolved secret; the editable check must agree, or env-shaped
    // providers can never have their credential updated at all.
    let auth_kind = config
        .auth_kind
        .strip_suffix("_env")
        .unwrap_or(&config.auth_kind);
    let supported = matches!(
        auth_kind,
        "none"
            | "bearer"
            | "anthropic_key"
            | "gemini_key"
            | "elevenlabs_key"
            | "fal_key"
            | "aws_sigv4"
    );
    let safe_shape = auth_kind == "aws_sigv4"
        || config.credential.as_object().is_none_or(|values| {
            values
                .keys()
                .all(|key| matches!(key.as_str(), "api_key" | "api_key_env" | "workspace_id"))
        });
    plugin::active_plugin()
        .credential_editable(config)
        .unwrap_or(!plugin_servers::external_account(config) && supported && safe_shape)
}

pub(crate) fn merge_kept_credentials(incoming: &mut Json, existing: &Json) {
    let (Json::Object(incoming_map), Json::Object(existing_map)) = (&mut *incoming, existing)
    else {
        return;
    };
    let has_keep = incoming_map
        .values()
        .any(|value| matches!(value, Json::String(text) if text == CREDENTIAL_KEEP));
    for (key, value) in incoming_map.iter_mut() {
        if matches!(value, Json::String(text) if text == CREDENTIAL_KEEP)
            && let Some(preserved) = existing_map.get(key)
        {
            *value = preserved.clone();
        }
    }
    if has_keep {
        for (key, value) in existing_map {
            incoming_map
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
    }
}
