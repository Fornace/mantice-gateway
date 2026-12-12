use crate::*;

pub(crate) use super::anthropic_cache::apply_cache_breakpoints;
use super::anthropic_chat::anthropic_chat_request;

/// True when this prepared request carries a native Anthropic body for an
/// Anthropic client: direct preparation of the original `/v1/messages`
/// body. The upstream response is already in the client's own protocol, so
/// it passes through verbatim and gateway body-field injections are
/// suppressed (header forms stay).
pub(crate) fn native_anthropic(prepared: &PreparedRequest, shape: ClientShape) -> bool {
    prepared.direct && prepared.provider_shape == "anthropic" && shape == ClientShape::Anthropic
}

/// Prepend the Claude Code billing marker as the first system block unless one
/// is already present.
fn inject_billing_system(body: &mut Json, marker: &str) {
    let Json::Object(fields) = body else {
        return;
    };
    if let Some(Json::Array(items)) = fields.get("system")
        && items
            .first()
            .and_then(|block| block.get("text"))
            .and_then(Json::as_str)
            .is_some_and(|text| text.starts_with("x-anthropic-billing-header:"))
    {
        return;
    }
    let block = object([
        ("type", Json::string("text")),
        ("text", Json::string(marker)),
    ]);
    let system = match fields.get("system") {
        None => Json::Array(vec![block]),
        Some(Json::String(text)) => Json::Array(vec![
            block,
            object([("type", Json::string("text")), ("text", Json::string(text))]),
        ]),
        Some(Json::Array(items)) => {
            let mut blocks = Vec::with_capacity(items.len() + 1);
            blocks.push(block);
            blocks.extend(items.iter().cloned());
            Json::Array(blocks)
        }
        Some(other) => other.clone(),
    };
    fields.insert("system".to_string(), system);
}

fn uuid_v4_from_hex(hex: &str) -> String {
    let h = &hex[..32];
    let variant_nibble = match u8::from_str_radix(&h[16..17], 16).unwrap_or(0) & 0x03 {
        0 => '8',
        1 => '9',
        2 => 'a',
        _ => 'b',
    };
    format!(
        "{}-{}-4{}-{}{}-{}",
        &h[0..8],
        &h[8..12],
        &h[13..16],
        variant_nibble,
        &h[17..20],
        &h[20..32]
    )
}

fn cli_session_id(session_key: Option<&str>) -> Result<String, String> {
    let digest = match session_key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => sha256_hex(format!("claude-cli-session:{key}").as_bytes()),
        None => sha256_hex(crate::secure_random::secret()?.as_bytes()),
    };
    Ok(uuid_v4_from_hex(&digest))
}

fn cli_device_id(config: &ProviderConfig) -> String {
    sha256_hex(format!("claude-cli-device:{}", config.id).as_bytes())
}

fn inject_cli_metadata(body: &mut Json, config: &ProviderConfig, session_id: &str) {
    let Json::Object(fields) = body else {
        return;
    };
    let already_set = fields
        .get("metadata")
        .and_then(|meta| meta.get("user_id"))
        .and_then(Json::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    if already_set {
        return;
    }
    let account_uuid = config
        .credential
        .get("anthropic_account_id")
        .and_then(Json::as_str)
        .unwrap_or("");
    let user_id = object([
        ("device_id", Json::string(cli_device_id(config))),
        ("account_uuid", Json::string(account_uuid)),
        ("session_id", Json::string(session_id)),
    ])
    .encode();
    match fields.get_mut("metadata") {
        Some(Json::Object(meta)) => {
            meta.insert("user_id".to_string(), Json::string(user_id));
        }
        None | Some(Json::Null) => {
            fields.insert(
                "metadata".to_string(),
                object([("user_id", Json::string(user_id))]),
            );
        }
        _ => {}
    }
}

fn apply_claude_cli_headers(headers: &mut Vec<(String, String)>, session_id: &str) {
    let mut betas: Vec<String> = ANTHROPIC_CLI_BETA
        .split(',')
        .map(|token| token.to_string())
        .collect();
    headers.retain(|(name, value)| {
        if name.eq_ignore_ascii_case("anthropic-beta") {
            for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                if !betas.iter().any(|existing| existing == token) {
                    betas.push(token.to_string());
                }
            }
            return false;
        }
        true
    });
    let stainless_os = if cfg!(target_os = "macos") {
        "MacOS"
    } else {
        "Linux"
    };
    let stainless_arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    headers.push(("Accept".to_string(), "application/json".to_string()));
    headers.push(("anthropic-beta".to_string(), betas.join(",")));
    headers.push((
        "anthropic-dangerous-direct-browser-access".to_string(),
        "true".to_string(),
    ));
    headers.push((
        "User-Agent".to_string(),
        ANTHROPIC_CLI_USER_AGENT.to_string(),
    ));
    headers.push(("x-app".to_string(), "cli".to_string()));
    headers.push((
        "X-Claude-Code-Session-Id".to_string(),
        session_id.to_string(),
    ));
    headers.push(("X-Stainless-Arch".to_string(), stainless_arch.to_string()));
    headers.push(("X-Stainless-Lang".to_string(), "js".to_string()));
    headers.push(("X-Stainless-OS".to_string(), stainless_os.to_string()));
    headers.push((
        "X-Stainless-Package-Version".to_string(),
        "0.128.0".to_string(),
    ));
    headers.push(("X-Stainless-Retry-Count".to_string(), "0".to_string()));
    headers.push(("X-Stainless-Runtime".to_string(), "node".to_string()));
    headers.push((
        "X-Stainless-Runtime-Version".to_string(),
        "v26.12.1".to_string(),
    ));
    headers.push(("X-Stainless-Timeout".to_string(), "600".to_string()));
}

pub(crate) fn prepare_anthropic(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
    session_key: Option<&str>,
) -> Result<PreparedRequest, String> {
    let base_url = resolved_provider_base_url(config)?;
    let direct = shape == ClientShape::Anthropic;
    let mut output = if direct {
        let mut value = body.clone();
        if let Some(model_value) = value.get_mut("model") {
            *model_value = Json::string(model);
        }
        // Anthropic requires max_tokens. An explicit caller value (including
        // the documented 0 cache-prewarm form) passes through; an absent or
        // null one resolves to the model's documented output limit, and an
        // unknown model fails loudly rather than inventing a default.
        if value
            .get("max_tokens")
            .is_none_or(|v| matches!(v, Json::Null))
        {
            let required = anthropic_required_max_tokens(body, model)?;
            let Json::Object(fields) = &mut value else {
                return Err("Anthropic request body must be an object".to_string());
            };
            fields.insert("max_tokens".to_string(), Json::number(required));
        }
        value
    } else {
        anthropic_chat_request(model, body, anthropic_required_max_tokens(body, model)?)?
    };
    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("anthropic-version".to_string(), "2023-06-01".to_string()),
    ];
    let oauth = anthropic_oauth_credential(config);
    let session_id = if oauth {
        Some(cli_session_id(session_key)?)
    } else {
        None
    };
    if let Some(session_id) = session_id.as_deref() {
        inject_billing_system(&mut output, ANTHROPIC_OAUTH_BILLING_SYSTEM);
        inject_cli_metadata(&mut output, config, session_id);
    }
    apply_cache_breakpoints(&mut output, !direct);
    apply_provider_auth(config, &mut headers)?;
    if let Some(session_id) = session_id.as_deref() {
        apply_claude_cli_headers(&mut headers, session_id);
    }
    let url = if oauth {
        format!("{}/v1/messages?beta=true", base_url.trim_end_matches('/'))
    } else {
        format!("{}/v1/messages", base_url.trim_end_matches('/'))
    };
    Ok(PreparedRequest {
        url,
        method: "POST".to_string(),
        headers,
        body: output.encode().into_bytes(),
        direct,
        legacy_completion_chat_adapter: false,
        provider_shape: "anthropic".to_string(),
        adapter: None,
    })
}

#[cfg(test)]
mod tests;
