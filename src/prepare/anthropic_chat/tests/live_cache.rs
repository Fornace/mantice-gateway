//! Live wire check through the real prepare path; ignored unless a real key
//! is provided. Kept apart from the offline tests so the offline suites stay
//! hermetic.
use super::*;

/// Live check through the real wire build: the tool-bearing translated body
/// must carry message-boundary cache_control bytes onto the wire, and a
/// second identical call must read the prompt cache it wrote.
#[test]
#[ignore = "real-path manual check: set MANTICE_ANTHROPIC_LIVE_KEY and run with --ignored"]
fn live_translated_tool_conversation_writes_then_reads_prompt_cache() {
    let Ok(key) = std::env::var("MANTICE_ANTHROPIC_LIVE_KEY") else {
        eprintln!("skipping: MANTICE_ANTHROPIC_LIVE_KEY not set");
        return;
    };
    let config = ProviderConfig {
        plugin_id: None,
        owner: None,
        id: "live-anthropic".into(),
        name: "Live Anthropic".into(),
        kind: "anthropic".into(),
        protocol: "anthropic".into(),
        base_url: "https://api.anthropic.com".into(),
        auth_kind: "anthropic_key".into(),
        credential: object([("api_key", Json::string(key))]),
        adapters: BTreeMap::new(),
        timeout_ms: 60_000,
        enabled: true,
    };
    let candidate = Candidate {
        provider: Arc::new(Provider {
            config: std::sync::RwLock::new(config.clone()),
            compiled_adapters: BTreeMap::new(),
            health: Arc::new(std::sync::Mutex::new(ProviderHealth::default())),
        }),
        deployment: Arc::new(Deployment {
            config: DeploymentConfig {
                id: "live-dep".into(),
                provider_id: config.id.clone(),
                model_group: "claude".into(),
                upstream_model: "claude-sonnet-4-5".into(),
                priority: 1,
                weight: 1,
                enabled: true,
                input_cost_per_token: 0.0,
                cached_input_cost_per_token: 0.0,
                output_cost_per_token: 0.0,
                batch_pricing: None,
                idle_hours: None,
                params: object([] as [(&str, Json); 0]),
            },
            health: Arc::new(std::sync::Mutex::new(ProviderHealth::default())),
        }),
        group: "claude".into(),
        failover_depth: 0,
        capability_limit: None,
        input_limit: None,
        delivery: DeliveryStrategy::Native,
    };
    // Execution-unique prefix: a rerun inside the cache TTL must not read a
    // cache an earlier run wrote, so call1 deterministically creates and
    // call2 reads.
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .expect("system clock must be after the Unix epoch");
    let filler = format!(
        "Prompt-cache chain verification nonce {nonce}. {}",
        "Prompt-cache chain verification text block. ".repeat(400)
    );
    let body = object([
        ("max_tokens", Json::number(512)),
        (
            "tools",
            Json::Array(vec![object([
                ("type", Json::string("function")),
                (
                    "function",
                    object([
                        ("name", Json::string("report")),
                        (
                            "description",
                            Json::string("Report the verification verdict"),
                        ),
                        (
                            "parameters",
                            object([
                                ("type", Json::string("object")),
                                (
                                    "properties",
                                    object([(
                                        "verdict",
                                        object([("type", Json::string("string"))]),
                                    )]),
                                ),
                                ("required", Json::Array(vec![Json::string("verdict")])),
                            ]),
                        ),
                    ]),
                ),
            ])]),
        ),
        (
            "tool_choice",
            object([
                ("type", Json::string("function")),
                ("function", object([("name", Json::string("report"))])),
            ]),
        ),
        (
            "messages",
            Json::Array(vec![
                object([
                    ("role", Json::string("system")),
                    ("content", Json::string(&filler)),
                ]),
                object([
                    ("role", Json::string("user")),
                    (
                        "content",
                        Json::string("Call the report tool with verdict live-ok."),
                    ),
                ]),
            ]),
        ),
    ]);
    let prepared = crate::inference::prepare::prepare_json_request(
        &config,
        &candidate,
        ClientShape::OpenAiChat,
        "claude-sonnet-4-5",
        &body,
        false,
        None,
    )
    .unwrap();
    let wire = String::from_utf8_lossy(&prepared.body);
    assert!(
        wire.contains("\"cache_control\""),
        "message-boundary cache_control missing from wire body"
    );
    let limits = UpstreamHttpLimits::new(16_384);
    let mut readings = Vec::new();
    for _ in 0..2 {
        let response = curl_request(
            &prepared.method,
            &prepared.url,
            &prepared.headers,
            &prepared.body,
            60_000,
            5_000,
            limits,
        )
        .unwrap();
        assert_eq!(
            response.status,
            200,
            "upstream body: {}",
            String::from_utf8_lossy(&response.body)
        );
        let value = Json::parse(&response.body).unwrap();
        let usage = value.get("usage").unwrap();
        readings.push((
            usage
                .get("cache_creation_input_tokens")
                .and_then(Json::as_u64)
                .unwrap_or(0),
            usage
                .get("cache_read_input_tokens")
                .and_then(Json::as_u64)
                .unwrap_or(0),
        ));
    }
    eprintln!("live tool-bearing cache readings: {readings:?}");
    assert!(readings[0].0 > 0, "first call must create cache");
    assert!(readings[1].1 > 0, "second call must read cache");
}
