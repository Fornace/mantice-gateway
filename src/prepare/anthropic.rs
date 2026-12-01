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

/// Prepend the Claude Code billing marker as the first system block. Anthropic
/// gates subscription OAuth inference on this marker, not on transport
/// fingerprints: plain curl with the marker passes where the CLI-lookalike
/// headers alone are rejected with a bare 429.
fn inject_billing_system(body: &mut Json, marker: &str) {
    let Json::Object(fields) = body else {
        return;
    };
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

pub(crate) fn prepare_anthropic(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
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
    if oauth {
        inject_billing_system(&mut output, ANTHROPIC_OAUTH_BILLING_SYSTEM);
    }
    apply_cache_breakpoints(&mut output, !direct);
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!("{}/v1/messages", base_url.trim_end_matches('/')),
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
mod tests {
    use super::*;

    fn oauth_config() -> ProviderConfig {
        ProviderConfig {
            plugin_id: None,
            owner: None,
            id: "anthropic-oauth".into(),
            name: "Anthropic OAuth".into(),
            kind: "anthropic".into(),
            protocol: "anthropic".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_kind: "anthropic_key".into(),
            credential: object([("api_key", Json::string("sk-ant-oat-test"))]),
            adapters: BTreeMap::new(),
            timeout_ms: 60_000,
            enabled: true,
        }
    }

    /// The subscription billing marker stays the FIRST system block and the
    /// cache breakpoint lands on the LAST system block.
    #[test]
    fn oauth_billing_marker_first_breakpoint_last_system_block() {
        let body = Json::parse(
            br#"{"model":"claude-sonnet-4-5","max_tokens":16,"system":[{"type":"text","text":"operator rules"}],"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .unwrap();
        let prepared = prepare_anthropic(
            &oauth_config(),
            ClientShape::Anthropic,
            "claude-sonnet-4-5",
            &body,
        )
        .unwrap();
        assert!(prepared.direct);
        let wire = Json::parse(&prepared.body).unwrap();
        let system = wire.get("system").and_then(Json::as_array).unwrap();
        assert_eq!(system.len(), 2);
        assert_eq!(
            system[0].get("text").and_then(Json::as_str),
            Some(ANTHROPIC_OAUTH_BILLING_SYSTEM)
        );
        assert!(system[0].get("cache_control").is_none());
        assert!(system[1].get("cache_control").is_some());
        // OAuth beta header present exactly once.
        let betas: Vec<&str> = prepared
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"))
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(betas, vec!["oauth-2025-04-20"]);
    }

    /// A federated anthropic account (oauth2_refresh) rides the same OAuth
    /// lane: bearer auth, beta header, billing marker as first system block.
    #[test]
    fn oauth2_refresh_anthropic_gets_the_oauth_lane() {
        let config = ProviderConfig {
            auth_kind: "oauth2_refresh".into(),
            credential: object([("access_token", Json::string("opaque-rotated-token"))]),
            ..oauth_config()
        };
        let body = Json::parse(
            br#"{"model":"claude-sonnet-4-5","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
        )
        .unwrap();
        assert!(anthropic_oauth_credential(&config));
        let prepared =
            prepare_anthropic(&config, ClientShape::Anthropic, "claude-sonnet-4-5", &body).unwrap();
        let wire = Json::parse(&prepared.body).unwrap();
        assert_eq!(
            wire.get("system")
                .and_then(Json::as_array)
                .and_then(|blocks| blocks.first())
                .and_then(|block| block.get("text"))
                .and_then(Json::as_str),
            Some(ANTHROPIC_OAUTH_BILLING_SYSTEM)
        );
        assert_eq!(
            prepared
                .headers
                .iter()
                .find(|(name, _)| name == "anthropic-beta")
                .map(|(_, value)| value.as_str()),
            Some("oauth-2025-04-20")
        );
        assert_eq!(
            prepared
                .headers
                .iter()
                .find(|(name, _)| name == "Authorization")
                .map(|(_, value)| value.as_str()),
            Some("Bearer opaque-rotated-token")
        );
    }

    #[test]
    fn translated_openai_body_uses_full_translation() {
        let config = ProviderConfig {
            plugin_id: None,
            owner: None,
            auth_kind: "anthropic_key".into(),
            credential: object([("api_key", Json::string("sk-ant-api-test"))]),
            ..oauth_config()
        };
        let body = Json::parse(
            br#"{"model":"claude-sonnet-4-5","max_tokens":16,"messages":[{"role":"user","content":"hi"},{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"f","arguments":"{}"}}]},{"role":"tool","tool_call_id":"c1","content":"ok"}]}"#,
        )
        .unwrap();
        let prepared =
            prepare_anthropic(&config, ClientShape::OpenAiChat, "claude-sonnet-4-5", &body)
                .unwrap();
        assert!(!prepared.direct);
        let wire = String::from_utf8_lossy(&prepared.body);
        assert!(wire.contains("\"tool_use\""));
        assert!(wire.contains("\"tool_result\""));
    }
}
