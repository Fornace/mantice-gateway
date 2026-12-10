//! Tests for candidate JSON preparation: cache-breakpoint survival through
//! the adapter, and native Anthropic passthrough protections (F3-F5, F10).

use super::*;
use std::sync::{Mutex, RwLock};

fn anthropic_config(auth_kind: &str, credential: Json) -> ProviderConfig {
    ProviderConfig {
        plugin_id: None,
        owner: None,
        id: "anthropic-test".into(),
        name: "Anthropic Test".into(),
        kind: "anthropic".into(),
        protocol: "anthropic".into(),
        base_url: "https://api.anthropic.com".into(),
        auth_kind: auth_kind.into(),
        credential,
        adapters: BTreeMap::new(),
        timeout_ms: 60_000,
        enabled: true,
    }
}

fn candidate(config: &ProviderConfig, params: Json, delivery: DeliveryStrategy) -> Candidate {
    Candidate {
        provider: Arc::new(Provider {
            config: RwLock::new(config.clone()),
            compiled_adapters: BTreeMap::new(),
            health: Arc::new(Mutex::new(ProviderHealth::default())),
        }),
        deployment: Arc::new(Deployment {
            config: DeploymentConfig {
                id: "dep-1".into(),
                provider_id: config.id.clone(),
                model_group: "claude".into(),
                upstream_model: "claude-test".into(),
                priority: 1,
                weight: 1,
                enabled: true,
                input_cost_per_token: 0.0,
                cached_input_cost_per_token: 0.0,
                output_cost_per_token: 0.0,
                batch_pricing: None,
                idle_hours: None,
                params,
            },
            health: Arc::new(Mutex::new(ProviderHealth::default())),
        }),
        group: "claude".into(),
        failover_depth: 0,
        capability_limit: None,
        input_limit: None,
        delivery,
    }
}

fn message(role: &str, content: &str) -> Json {
    object([
        ("role", Json::string(role)),
        ("content", Json::string(content)),
    ])
}

fn openai_body() -> Json {
    object([
        (
            "messages",
            Json::Array(vec![
                message("system", "sys"),
                message("user", "one"),
                message("assistant", "two"),
                message("user", "three"),
                message("assistant", "four"),
                message("user", "five"),
            ]),
        ),
        ("max_tokens", Json::number(16)),
    ])
}

fn last_block_marked(message: &Json) -> bool {
    message
        .get("content")
        .and_then(Json::as_array)
        .and_then(|blocks| blocks.last())
        .is_some_and(|block| block.get("cache_control").is_some())
}

/// B2/F2 regression: the translated Anthropic wire body must keep its
/// message-boundary (len-3/len-1) and system cache_control breakpoints AFTER
/// the default flatten adapter runs, all the way to the final wire bytes.
#[test]
fn translated_breakpoints_survive_adapter_flatten_to_wire_bytes() {
    let config = anthropic_config(
        "anthropic_key",
        object([("api_key", Json::string("sk-ant-test"))]),
    );
    let candidate = candidate(
        &config,
        object([] as [(&str, Json); 0]),
        DeliveryStrategy::Native,
    );
    let prepared = prepare_json_request(
        &config,
        &candidate,
        ClientShape::OpenAiChat,
        "claude-test",
        &openai_body(),
        false,
        None,
    )
    .unwrap();
    assert_eq!(prepared.provider_shape, "anthropic");
    let wire = Json::parse(&prepared.body).unwrap();
    let messages = wire.get("messages").and_then(Json::as_array).unwrap();
    let len = messages.len();
    assert!(last_block_marked(&messages[len - 3]));
    assert!(last_block_marked(&messages[len - 1]));
    assert!(!last_block_marked(&messages[0]));
    let system = wire.get("system").and_then(Json::as_array).unwrap();
    assert!(system.last().unwrap().get("cache_control").is_some());
    // And the raw bytes carry the breakpoints: nothing flattened them away.
    assert!(String::from_utf8_lossy(&prepared.body).contains("\"cache_control\""));
}

#[test]
fn native_anthropic_body_prepares_direct_with_protections() {
    let config = anthropic_config(
        "anthropic_key",
        object([("api_key", Json::string("sk-ant-oat-live-test"))]),
    );
    let params = object([
        ("temperature", Json::number(0)),
        ("reasoning_effort", Json::string("high")),
    ]);
    let candidate = candidate(&config, params, DeliveryStrategy::Native);
    let native = Json::parse(
        br#"{"model":"claude-sonnet-4-5","max_tokens":999,"stream":false,"require_metering":true,"max_cost_usd":0.5,"system":"be brief","messages":[{"role":"user","content":"hi"}]}"#,
    )
    .unwrap();
    let converted =
        anthropic_openai::to_upstream_openai(ClientShape::Anthropic, Some(native.clone()))
            .unwrap()
            .1
            .unwrap();
    let prepared = prepare_candidate_request(
        &config,
        &candidate,
        ClientShape::OpenAiChat,
        "claude-test",
        &converted,
        false,
        None,
        Some(&native),
        Some("context-1m-2025-08-07"),
    )
    .unwrap();
    assert!(prepared.direct);
    assert!(native_anthropic(&prepared, ClientShape::Anthropic));
    let wire = Json::parse(&prepared.body).unwrap();
    assert_eq!(
        wire.get("model").and_then(Json::as_str),
        Some("claude-test")
    );
    assert_eq!(wire.get("stream").and_then(Json::as_bool), Some(false));
    assert!(wire.get("require_metering").is_none());
    assert!(wire.get("max_cost_usd").is_none());
    // Whitelisted deployment key applied, non-whitelisted key not injected.
    assert_eq!(wire.get("temperature").and_then(Json::as_u64), Some(0));
    assert!(wire.get("reasoning_effort").is_none());
    // Client beta merged into ONE comma-joined header with the OAuth beta.
    let betas: Vec<&str> = prepared
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("anthropic-beta"))
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(betas.len(), 1);
    assert_eq!(
        betas[0],
        format!("{ANTHROPIC_CLI_BETA},context-1m-2025-08-07")
    );
}

#[test]
fn native_streaming_keeps_stream_true_only_on_native_delivery() {
    let config = anthropic_config(
        "anthropic_key",
        object([("api_key", Json::string("sk-ant-test"))]),
    );
    let body = |stream: bool| {
        Json::parse(
            format!(
                "{{\"model\":\"claude-test\",\"max_tokens\":16,\"stream\":{stream},\"messages\":[{{\"role\":\"user\",\"content\":\"hi\"}}]}}"
            )
            .as_bytes(),
        )
        .unwrap()
    };
    for (delivery, stream, expected) in [
        (DeliveryStrategy::Native, true, Some(true)),
        (DeliveryStrategy::BufferedToStream, true, None),
        (DeliveryStrategy::Native, false, Some(false)),
    ] {
        let candidate = candidate(&config, object([] as [(&str, Json); 0]), delivery);
        let native = body(stream);
        let converted =
            anthropic_openai::to_upstream_openai(ClientShape::Anthropic, Some(native.clone()))
                .unwrap()
                .1
                .unwrap();
        let prepared = prepare_candidate_request(
            &config,
            &candidate,
            ClientShape::OpenAiChat,
            "claude-test",
            &converted,
            false,
            None,
            Some(&native),
            None,
        )
        .unwrap();
        let wire = Json::parse(&prepared.body).unwrap();
        // Buffered delivery falls back to the converted path (direct=false);
        // native delivery keeps the original body with its own stream flag.
        assert_eq!(wire.get("stream").and_then(Json::as_bool), expected);
        assert_eq!(prepared.direct, delivery == DeliveryStrategy::Native);
    }
}

/// F3: once the converted body no longer equals a fresh conversion of the
/// original (diet, repair, bridge), native passthrough is dropped.
#[test]
fn mutated_converted_body_drops_native_passthrough() {
    let config = anthropic_config(
        "anthropic_key",
        object([("api_key", Json::string("sk-ant-test"))]),
    );
    let candidate = candidate(
        &config,
        object([] as [(&str, Json); 0]),
        DeliveryStrategy::Native,
    );
    let native = Json::parse(
        br#"{"model":"claude-test","max_tokens":16,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .unwrap();
    let mut converted =
        anthropic_openai::to_upstream_openai(ClientShape::Anthropic, Some(native.clone()))
            .unwrap()
            .1
            .unwrap();
    // Simulate a context diet rewriting the conversation content.
    if let Some(Json::Array(messages)) = converted.get_mut("messages") {
        if let Some(first) = messages.first_mut()
            && let Json::Object(fields) = first
        {
            fields.insert("content".into(), Json::string("trimmed"));
        }
    }
    let prepared = prepare_candidate_request(
        &config,
        &candidate,
        ClientShape::OpenAiChat,
        "claude-test",
        &converted,
        false,
        None,
        Some(&native),
        None,
    )
    .unwrap();
    assert!(!prepared.direct);
}

#[test]
fn capability_limit_clamps_native_max_tokens() {
    let config = anthropic_config(
        "anthropic_key",
        object([("api_key", Json::string("sk-ant-test"))]),
    );
    let mut target = candidate(
        &config,
        object([] as [(&str, Json); 0]),
        DeliveryStrategy::Native,
    );
    target.capability_limit = Some(32);
    let native = Json::parse(
        br#"{"model":"claude-test","max_tokens":999,"messages":[{"role":"user","content":"hi"}]}"#,
    )
    .unwrap();
    let converted =
        anthropic_openai::to_upstream_openai(ClientShape::Anthropic, Some(native.clone()))
            .unwrap()
            .1
            .unwrap();
    let prepared = prepare_candidate_request(
        &config,
        &target,
        ClientShape::OpenAiChat,
        "claude-test",
        &converted,
        false,
        None,
        Some(&native),
        None,
    )
    .unwrap();
    let wire = Json::parse(&prepared.body).unwrap();
    assert_eq!(wire.get("max_tokens").and_then(Json::as_u64), Some(32));
}
