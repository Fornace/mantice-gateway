use super::*;

fn candidate(group: &str, priority: u64, provider: &str, deployment_id: &str) -> Candidate {
    Candidate {
        provider: Arc::new(Provider {
            config: RwLock::new(ProviderConfig {
                plugin_id: None,
                owner: None,
                id: provider.to_string(),
                name: provider.to_string(),
                kind: "openai".into(),
                protocol: "openai".into(),
                base_url: "https://example.invalid".into(),
                auth_kind: "bearer".into(),
                credential: Json::Null,
                adapters: BTreeMap::new(),
                timeout_ms: 30_000,
                enabled: true,
            }),
            compiled_adapters: BTreeMap::new(),
            health: Arc::new(Mutex::new(ProviderHealth::default())),
        }),
        deployment: Arc::new(Deployment {
            config: DeploymentConfig {
                id: deployment_id.to_string(),
                provider_id: provider.to_string(),
                model_group: group.to_string(),
                upstream_model: "m".to_string(),
                priority,
                weight: 1,
                enabled: true,
                input_cost_per_token: 0.0,
                cached_input_cost_per_token: 0.0,
                output_cost_per_token: 0.0,
                batch_pricing: None,
                idle_hours: None,
                params: Json::Null,
            },
            health: Arc::new(Mutex::new(ProviderHealth::default())),
        }),
        group: group.to_string(),
        failover_depth: 0,
        capability_limit: None,
        input_limit: None,
        delivery: DeliveryStrategy::Native,
    }
}

fn deployment_of(provider: &str, inflight: u64) -> Arc<Deployment> {
    let candidate = candidate("sol", 0, provider, &format!("{provider}-1"));
    let mut deployment = Deployment {
        config: candidate.deployment.config.clone(),
        health: Arc::new(Mutex::new(ProviderHealth::default())),
    };
    deployment.config.id = format!("{provider}-d");
    *deployment.health.lock().unwrap() = ProviderHealth {
        inflight,
        ..ProviderHealth::default()
    };
    Arc::new(deployment)
}

fn ids(candidates: &[Candidate]) -> Vec<&str> {
    candidates
        .iter()
        .map(|c| c.deployment.config.id.as_str())
        .collect()
}

fn place(
    deployments: &[Arc<Deployment>],
    session_key: &str,
    candidates: &mut [Candidate],
    now: u64,
) {
    place_at(deployments, Some(session_key), candidates, now);
}

#[test]
fn fresh_session_binds_to_the_least_loaded_account_once() {
    let key = sha256_hex(b"placement-fresh");
    let deployments = vec![deployment_of("sol-a", 3), deployment_of("sol-b", 1)];
    let mut candidates = vec![
        candidate("sol", 0, "sol-a", "sol-a-1"),
        candidate("sol", 0, "sol-b", "sol-b-1"),
    ];
    place(&deployments, &key, &mut candidates, 1_000);
    assert_eq!(ids(&candidates), vec!["sol-b-1", "sol-a-1"]);
    assert_eq!(live_binding(&key, 1_001).as_deref(), Some("sol-b"));
}

#[test]
fn bound_session_reuses_the_binding_without_rebalancing() {
    let key = sha256_hex(b"placement-reuse");
    let busy_b = vec![deployment_of("sol-a", 0), deployment_of("sol-b", 5)];
    let mut candidates = vec![
        candidate("sol", 0, "sol-a", "sol-a-1"),
        candidate("sol", 0, "sol-b", "sol-b-1"),
    ];
    place(&busy_b, &key, &mut candidates, 1_000);
    assert_eq!(ids(&candidates), vec!["sol-a-1", "sol-b-1"]);
    // Loads reversed on the next turn: the binding still wins.
    let flipped = vec![deployment_of("sol-a", 0), deployment_of("sol-b", 9)];
    let mut next_turn = vec![
        candidate("sol", 0, "sol-a", "sol-a-1"),
        candidate("sol", 0, "sol-b", "sol-b-1"),
    ];
    place(&flipped, &key, &mut next_turn, 1_002);
    assert_eq!(ids(&next_turn), vec!["sol-a-1", "sol-b-1"]);
    assert_eq!(live_binding(&key, 1_003).as_deref(), Some("sol-a"));
}

#[test]
fn idle_binding_expires_and_replaces_by_current_load() {
    let key = sha256_hex(b"placement-expiry");
    let initial = vec![deployment_of("sol-a", 2), deployment_of("sol-b", 1)];
    let mut candidates = vec![
        candidate("sol", 0, "sol-a", "sol-a-1"),
        candidate("sol", 0, "sol-b", "sol-b-1"),
    ];
    place(&initial, &key, &mut candidates, 1_000);
    assert_eq!(live_binding(&key, 1_001).as_deref(), Some("sol-b"));
    let after_ttl = vec![deployment_of("sol-a", 0), deployment_of("sol-b", 4)];
    place(&after_ttl, &key, &mut candidates, 1_000 + TTL_SECONDS + 1);
    assert_eq!(ids(&candidates), vec!["sol-a-1", "sol-b-1"]);
    assert_eq!(
        live_binding(&key, 1_000 + TTL_SECONDS + 2).as_deref(),
        Some("sol-a")
    );
}

#[test]
fn binding_is_invalidated_when_the_destination_disappears() {
    let key = sha256_hex(b"placement-gone");
    let initial = vec![deployment_of("sol-a", 2), deployment_of("sol-b", 1)];
    let mut candidates = vec![
        candidate("sol", 0, "sol-a", "sol-a-1"),
        candidate("sol", 0, "sol-b", "sol-b-1"),
    ];
    place(&initial, &key, &mut candidates, 1_000);
    assert_eq!(live_binding(&key, 1_001).as_deref(), Some("sol-b"));
    // sol-b removed from the tier: only sol-a remains deployed, so the
    // stale binding is dropped and the single-account tier never rebinds.
    let shrunken = vec![deployment_of("sol-a", 1)];
    let mut next = vec![candidate("sol", 0, "sol-a", "sol-a-1")];
    place(&shrunken, &key, &mut next, 1_002);
    assert_eq!(ids(&next), vec!["sol-a-1"]);
    assert_eq!(live_binding(&key, 1_003), None);
}

#[test]
fn circuit_open_keeps_the_binding_and_falls_through() {
    let key = sha256_hex(b"placement-cooling");
    let deployments = vec![deployment_of("sol-a", 3), deployment_of("sol-b", 1)];
    let mut candidates = vec![
        candidate("sol", 0, "sol-a", "sol-a-1"),
        candidate("sol", 0, "sol-b", "sol-b-1"),
    ];
    place(&deployments, &key, &mut candidates, 1_000);
    assert_eq!(live_binding(&key, 1_001).as_deref(), Some("sol-b"));
    // sol-b circuit-open: it is absent from the ready block but still
    // deployed. The binding survives and the stable order serves sol-a.
    let mut cooling = vec![candidate("sol", 0, "sol-a", "sol-a-1")];
    place(&deployments, &key, &mut cooling, 1_002);
    assert_eq!(ids(&cooling), vec!["sol-a-1"]);
    assert_eq!(live_binding(&key, 1_003).as_deref(), Some("sol-b"));
}

#[test]
fn single_account_tier_never_binds() {
    let key = sha256_hex(b"placement-single");
    let deployments = vec![deployment_of("sol-a", 0)];
    let mut candidates = vec![candidate("sol", 0, "sol-a", "sol-a-1")];
    place(&deployments, &key, &mut candidates, 1_000);
    assert_eq!(ids(&candidates), vec!["sol-a-1"]);
    assert_eq!(live_binding(&key, 1_001), None);
}

#[test]
fn empty_plan_with_session_key_returns_instead_of_panicking() {
    // Every route of the requested group can be quarantined (all circuits
    // open), which is exactly when the model-intelligence judge re-queried
    // the group. An empty candidate slice with a session key must be a
    // no-op, not a leading-tier panic that kills the gateway.
    let key = sha256_hex(b"placement-empty");
    let deployments = vec![deployment_of("sol-a", 0)];
    let mut candidates: Vec<Candidate> = Vec::new();
    place(&deployments, &key, &mut candidates, 1_000);
    assert!(candidates.is_empty());
    assert_eq!(live_binding(&key, 1_001), None);
}
