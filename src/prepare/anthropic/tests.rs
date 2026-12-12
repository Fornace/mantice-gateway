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
        Some("sess-test-1"),
    )
    .unwrap();
    assert!(prepared.direct);
    assert!(prepared.url.ends_with("/v1/messages?beta=true"));
    let wire = Json::parse(&prepared.body).unwrap();
    let system = wire.get("system").and_then(Json::as_array).unwrap();
    assert_eq!(system.len(), 2);
    assert_eq!(
        system[0].get("text").and_then(Json::as_str),
        Some(ANTHROPIC_OAUTH_BILLING_SYSTEM)
    );
    assert!(system[0].get("cache_control").is_none());
    assert!(system[1].get("cache_control").is_some());
    // OAuth beta header present exactly once with CLI betas.
    let betas: Vec<&str> = prepared
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"))
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(betas, vec![ANTHROPIC_CLI_BETA]);
    assert!(prepared.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("user-agent") && value == ANTHROPIC_CLI_USER_AGENT
    }));
    assert!(
        prepared
            .headers
            .iter()
            .any(|(name, value)| name == "x-app" && value == "cli")
    );
    assert!(
        !prepared
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("n"))
    );
}

/// A federated anthropic account (oauth2_refresh) rides the same OAuth
/// lane: bearer auth, CLI headers, beta header, billing marker, metadata.
#[test]
fn oauth2_refresh_anthropic_gets_the_oauth_lane() {
    let config = ProviderConfig {
        auth_kind: "oauth2_refresh".into(),
        credential: object([
            ("access_token", Json::string("opaque-rotated-token")),
            ("anthropic_account_id", Json::string("acct-uuid-123")),
        ]),
        ..oauth_config()
    };
    let body = Json::parse(
        br#"{"model":"claude-sonnet-4-5","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .unwrap();
    assert!(anthropic_oauth_credential(&config));
    let prepared = prepare_anthropic(
        &config,
        ClientShape::Anthropic,
        "claude-sonnet-4-5",
        &body,
        Some("sess-1"),
    )
    .unwrap();
    assert!(prepared.url.ends_with("/v1/messages?beta=true"));
    let wire = Json::parse(&prepared.body).unwrap();
    assert_eq!(
        wire.get("system")
            .and_then(Json::as_array)
            .and_then(|blocks| blocks.first())
            .and_then(|block| block.get("text"))
            .and_then(Json::as_str),
        Some(ANTHROPIC_OAUTH_BILLING_SYSTEM)
    );
    let user_id = wire
        .get("metadata")
        .and_then(|meta| meta.get("user_id"))
        .and_then(Json::as_str)
        .expect("metadata.user_id set");
    assert!(user_id.contains("\"account_uuid\":\"acct-uuid-123\""));
    assert_eq!(
        prepared
            .headers
            .iter()
            .find(|(name, _)| name == "anthropic-beta")
            .map(|(_, value)| value.as_str()),
        Some(ANTHROPIC_CLI_BETA)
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
    let prepared = prepare_anthropic(
        &config,
        ClientShape::OpenAiChat,
        "claude-sonnet-4-5",
        &body,
        None,
    )
    .unwrap();
    assert!(!prepared.direct);
    assert!(prepared.url.ends_with("/v1/messages"));
    let wire = String::from_utf8_lossy(&prepared.body);
    assert!(wire.contains("\"tool_use\""));
    assert!(wire.contains("\"tool_result\""));
}
