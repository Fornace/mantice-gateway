use super::*;

struct Fixture(Database);
impl Fixture {
    fn new() -> Self {
        Self(
            Database::new(format!(
                "/tmp/mantice-session-recovery-{}.db",
                random_secret()
            ))
            .unwrap(),
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.path));
        }
    }
}

#[test]
fn preference_survives_reopen_and_expires() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"session");
    let registry = sha256_hex(b"registry");
    let route = sha256_hex(b"destination");
    store::save(&fixture.0, &scope, None, &registry, &route, 100).unwrap();
    let reopened = Database::new(fixture.0.path.to_string()).unwrap();
    let preference = store::load(&reopened, &scope, 101).unwrap().unwrap();
    assert_eq!(preference.registry, registry);
    assert_eq!(preference.destination, route);
    assert!(
        store::load(&reopened, &scope, 100 + store::TTL)
            .unwrap()
            .is_none()
    );
}

#[test]
fn stale_completion_cannot_overwrite_a_new_preference() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"session");
    let registry = sha256_hex(b"registry");
    let first = sha256_hex(b"first");
    let second = sha256_hex(b"second");
    store::save(&fixture.0, &scope, None, &registry, &first, 100).unwrap();
    // A request that began when no preference existed must not replace it.
    store::save(&fixture.0, &scope, None, &registry, &second, 101).unwrap();
    let observed = store::load(&fixture.0, &scope, 102).unwrap().unwrap();
    assert_eq!(observed.destination, first);
    store::save(&fixture.0, &scope, Some(&observed), &registry, &second, 103).unwrap();
    store::save(&fixture.0, &scope, Some(&observed), &registry, &first, 104).unwrap();
    assert_eq!(
        store::load(&fixture.0, &scope, 105)
            .unwrap()
            .unwrap()
            .destination,
        second
    );
}

#[test]
fn observed_preference_renews_after_request_crosses_idle_expiry() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"session");
    let digest = sha256_hex(b"route");
    store::save(&fixture.0, &scope, None, &digest, &digest, 100).unwrap();
    let observed = store::load(&fixture.0, &scope, 101).unwrap().unwrap();
    store::save(
        &fixture.0,
        &scope,
        Some(&observed),
        &digest,
        &digest,
        100 + store::TTL,
    )
    .unwrap();
    assert_eq!(
        store::load(&fixture.0, &scope, 100 + store::TTL)
            .unwrap()
            .unwrap()
            .destination,
        digest
    );
}

#[test]
fn preference_storage_is_bounded_and_write_contention_is_optional() {
    let fixture = Fixture::new();
    let connection = fixture.0.connect().unwrap();
    connection.exec("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<4100)
        INSERT INTO session_route_preferences SELECT printf('%064x',x),printf('%064x',1),printf('%064x',2),printf('%064x',3),10000 FROM n;").unwrap();
    let scope = sha256_hex(b"session");
    let digest = sha256_hex(b"route");
    store::save(&fixture.0, &scope, None, &digest, &digest, 9000).unwrap();
    let mut count = connection
        .prepare("SELECT COUNT(*) FROM session_route_preferences")
        .unwrap();
    count.step().unwrap();
    assert_eq!(count.integer(0), 4096);
    drop(count);
    connection.exec("BEGIN IMMEDIATE;").unwrap();
    let started = Instant::now();
    assert!(store::save(&fixture.0, &scope, None, &digest, &digest, 9001).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
    connection.exec("ROLLBACK;").unwrap();
}

#[test]
fn failed_attempt_does_not_poison_a_later_completed_attempt() {
    let recovery = || Recovery {
        scope: session_scope::SessionScope::from_request(
            &HttpRequest {
                method: "POST".into(),
                path: "/v1/chat/completions".into(),
                headers: HashMap::from([(session_scope::HEADER.into(), "fixture".into())]),
                body: Vec::new(),
            },
            Some("token"),
            "model",
        ),
        observed: None,
        completed: false,
    };
    let outcome = |status, completed| inference_stream::Outcome {
        response: Ok(CurlResponse {
            status,
            content_type: "application/json".into(),
            body: Vec::new(),
            retry_after: None,
            wire: None,
        }),
        streaming: false,
        committed: false,
        started: false,
        upstream_failed: None,
        signature_error: None,
        completed,
        usage_frames: Vec::new(),
    };
    let mut state = recovery();
    state.observe(&outcome(400, false));
    assert!(!state.completed);
    state.observe(&outcome(200, true));
    assert!(state.completed);
    state.observe(&outcome(200, false));
    assert!(!state.completed);
}

fn tier_candidate(
    group: &str,
    depth: u64,
    priority: u64,
    provider: &str,
    deployment: &str,
) -> Candidate {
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
                id: deployment.to_string(),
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
        failover_depth: depth,
        capability_limit: None,
        input_limit: None,
        delivery: DeliveryStrategy::Native,
    }
}

fn recovery_preferring(candidate: &Candidate) -> Recovery {
    Recovery {
        scope: None,
        observed: Some(store::Preference {
            registry: configuration(
                &provider_config(candidate),
                &candidate.deployment.config,
                "m",
            ),
            destination: destination(candidate, "m"),
            revision: String::new(),
        }),
        completed: false,
    }
}

#[test]
fn warm_destination_leads_across_priority_tiers() {
    let mut candidates = vec![
        tier_candidate("zai", 0, 0, "zai-a", "zai-a-1"),
        tier_candidate("zai", 0, 0, "zai-b", "zai-b-1"),
        tier_candidate("sol", 1, 0, "sol-a", "sol-a-1"),
        tier_candidate("sol", 1, 0, "sol-b", "sol-b-1"),
    ];
    let learned_on = candidates[3].clone();
    recovery_preferring(&learned_on).reorder(&mut candidates, "m");
    let order: Vec<&str> = candidates
        .iter()
        .map(|c| c.deployment.config.id.as_str())
        .collect();
    assert_eq!(order, vec!["sol-b-1", "zai-a-1", "zai-b-1", "sol-a-1"]);
}

#[test]
fn same_tier_preference_still_leads() {
    let mut candidates = vec![
        tier_candidate("zai", 0, 0, "zai-a", "zai-a-1"),
        tier_candidate("zai", 0, 0, "zai-b", "zai-b-1"),
        tier_candidate("sol", 1, 0, "sol-a", "sol-a-1"),
    ];
    let learned_on = candidates[1].clone();
    recovery_preferring(&learned_on).reorder(&mut candidates, "m");
    let order: Vec<&str> = candidates
        .iter()
        .map(|c| c.deployment.config.id.as_str())
        .collect();
    assert_eq!(order, vec!["zai-b-1", "zai-a-1", "sol-a-1"]);
}

#[test]
fn preference_for_an_absent_route_keeps_the_plan() {
    let mut candidates = vec![
        tier_candidate("zai", 0, 0, "zai-a", "zai-a-1"),
        tier_candidate("sol", 1, 0, "sol-a", "sol-a-1"),
    ];
    let absent = tier_candidate("other", 2, 0, "other-a", "other-a-1");
    recovery_preferring(&absent).reorder(&mut candidates, "m");
    let order: Vec<&str> = candidates
        .iter()
        .map(|c| c.deployment.config.id.as_str())
        .collect();
    assert_eq!(order, vec!["zai-a-1", "sol-a-1"]);
}

#[test]
fn warm_destination_leads_even_with_interleaved_content_ranking() {
    let mut candidates = vec![
        tier_candidate("zai", 0, 0, "zai-a", "zai-a-1"),
        tier_candidate("sol", 1, 0, "sol-a", "sol-a-1"),
        tier_candidate("zai", 0, 0, "zai-b", "zai-b-1"),
    ];
    let learned_on = candidates[1].clone();
    recovery_preferring(&learned_on).reorder(&mut candidates, "m");
    let order: Vec<&str> = candidates
        .iter()
        .map(|c| c.deployment.config.id.as_str())
        .collect();
    assert_eq!(order, vec!["sol-a-1", "zai-a-1", "zai-b-1"]);
}
