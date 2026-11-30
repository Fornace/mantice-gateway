//! Vendor-lane behaviors of the federated join: anthropic OAuth defaults
//! and header discipline, provider id collisions, and the tier namespace.
use super::*;

fn anthropic_registry_with_providers(providers: Vec<ProviderConfig>) -> RoutingRegistry {
    RoutingRegistry {
        providers,
        deployments: Vec::new(),
        model_groups: vec![group("reasoning"), group("fast")],
        aliases: BTreeMap::new(),
        fallbacks: BTreeMap::new(),
    }
}

#[test]
fn anthropic_join_has_no_account_header_and_defaults_its_endpoint() {
    let anthropic_key = ProviderConfig {
        auth_kind: "anthropic_key".into(),
        credential: object([("api_key", Json::string("sk-ant-oat01-old"))]),
        ..subscription_provider(
            "anthropic-plan-a",
            "anthropic",
            "anthropic",
            "https://api.anthropic.com",
        )
    };
    let registry = RoutingRegistry {
        deployments: vec![deployment("anthropic-plan-a", "reasoning", 0, None)],
        ..anthropic_registry_with_providers(vec![anthropic_key])
    };
    let body = r#"{"kind":"anthropic","credential":{"token_url":"https://platform.claude.com/v1/oauth/token","client_id":"9d1c250a-e61b-44d9-88ed-5944d1962f5e","refresh_token":"r","access_token":"sk-ant-oat01-new"},"account":{"identity":"org-uuid-1","tier":"max20","contributor":"usr_luca"}}"#.as_bytes().to_vec();
    let request = match parse_request(&body) {
        Ok(request) => request,
        Err(_) => panic!("valid anthropic join body was rejected"),
    };
    // Request did not carry protocol/base_url: derived defaults must apply.
    assert_eq!(request.protocol, "anthropic");
    assert_eq!(request.base_url, "https://api.anthropic.com");
    let planned = plan_federated_join(&registry, &request)
        .unwrap_or_else(|error| panic!("join failed: {}", error.code));
    assert_eq!(planned.provider_id, "anthropic-plan-usr-luca");
    let provider = planned
        .registry
        .providers
        .iter()
        .find(|provider| provider.id == "anthropic-plan-usr-luca")
        .unwrap();
    assert_eq!(provider.protocol, "anthropic");
    assert_eq!(provider.base_url, "https://api.anthropic.com");
    // Parsing must not stamp an unverified caller identity into the credential.
    assert!(provider.credential.get("anthropic_org_id").is_none());
}

fn metered_provider(kind: &str, protocol: &str, base_url: &str, id: &str) -> ProviderConfig {
    let mut metered = subscription_provider(id, kind, protocol, base_url);
    metered.auth_kind = "bearer".into();
    metered.credential = object([("api_key", Json::string("sk-metered"))]);
    metered
}

#[test]
fn no_anchor_is_a_409() {
    // Right kind, but the peer is metered, not subscription billing.
    let metered = metered_provider(
        "anthropic",
        "anthropic",
        ANTHROPIC_BASE,
        "anthropic-ondemand",
    );
    let registry = RoutingRegistry {
        deployments: vec![deployment("anthropic-ondemand", "reasoning", 5, None)],
        ..anthropic_registry_with_providers(vec![metered])
    };
    let error = plan(&registry, &join_body("anthropic", "acct-b", "luca"))
        .expect_err("metered peers cannot anchor a subscription join");
    assert_eq!(error.status, 409);
    assert_eq!(error.code, "no_anchor");
    assert_eq!(
        error.candidates,
        vec![("anthropic-ondemand".to_string(), "metered".to_string())]
    );
}

#[test]
fn metered_provider_with_organization_id_is_not_deduped() {
    // The metered key carries organization_id: it names the same account as
    // the join but is not a subscription peer, so the dedup must not hijack
    // it. The join falls through to the anchor path and clones a new
    // subscription provider, leaving the metered one untouched.
    let subscription = ProviderConfig {
        auth_kind: "anthropic_key".into(),
        credential: object([("api_key", Json::string("sk-ant-oat01-old"))]),
        ..subscription_provider(
            "anthropic-plan-a",
            "anthropic",
            "anthropic",
            "https://api.anthropic.com",
        )
    };
    let mut metered = subscription_provider(
        "anthropic-metered",
        "anthropic",
        "anthropic",
        "https://api.anthropic.com",
    );
    metered.auth_kind = "anthropic_key".into();
    metered.credential = object([
        ("api_key", Json::string("sk-ant-api03-metered")),
        ("organization_id", Json::string("org-uuid-1")),
    ]);
    // Different tier (priority 5) from the subscription clone (priority 0):
    // failover, not self-contention, so the namespace guard accepts it.
    let registry = RoutingRegistry {
        deployments: vec![
            deployment("anthropic-plan-a", "reasoning", 0, None),
            deployment("anthropic-metered", "reasoning", 5, None),
        ],
        ..anthropic_registry_with_providers(vec![subscription, metered])
    };
    let planned = plan(&registry, &join_body("anthropic", "org-uuid-1", "usr_luca"))
        .unwrap_or_else(|error| panic!("join failed: {}", error.code));
    assert!(!planned.updated);
    assert_eq!(planned.provider_id, "anthropic-plan-usr-luca");
    let metered = planned
        .registry
        .providers
        .iter()
        .find(|provider| provider.id == "anthropic-metered")
        .unwrap();
    assert_eq!(metered.auth_kind, "anthropic_key");
    assert_eq!(
        metered.credential.get("api_key").and_then(Json::as_str),
        Some("sk-ant-api03-metered")
    );
    assert_eq!(metered.owner, None);
    assert!(credential_lineage::validate_chat_peer_namespaces(&planned.registry).is_ok());
}

#[test]
fn no_anchor_body_lists_candidates_sorted_by_id() {
    // A metered peer with deployments and a stray provider without any:
    // the 409 body lists both, classified and sorted by id.
    let stray = metered_provider("anthropic", "anthropic", ANTHROPIC_BASE, "anthropic-api");
    let metered = metered_provider(
        "anthropic",
        "anthropic",
        ANTHROPIC_BASE,
        "anthropic-ondemand",
    );
    let registry = RoutingRegistry {
        deployments: vec![deployment("anthropic-ondemand", "reasoning", 5, None)],
        ..anthropic_registry_with_providers(vec![metered, stray])
    };
    let error = plan(&registry, &join_body("anthropic", "acct-b", "luca"))
        .expect_err("no subscription peer must anchor");
    assert_eq!(
        error.candidates,
        vec![
            ("anthropic-api".to_string(), "unknown".to_string()),
            ("anthropic-ondemand".to_string(), "metered".to_string()),
        ]
    );
    let body = error.body();
    assert_eq!(body.get("error").and_then(Json::as_str), Some("no_anchor"));
    let Json::Array(entries) = body.get("candidates").expect("candidates array") else {
        panic!("candidates must be an array");
    };
    let observed: Vec<(String, String)> = entries
        .iter()
        .map(|entry| {
            (
                entry.get("id").and_then(Json::as_str).unwrap().to_string(),
                entry
                    .get("billing")
                    .and_then(Json::as_str)
                    .unwrap()
                    .to_string(),
            )
        })
        .collect();
    assert_eq!(
        observed,
        vec![
            ("anthropic-api".to_string(), "unknown".to_string()),
            ("anthropic-ondemand".to_string(), "metered".to_string()),
        ]
    );
}

#[test]
fn dedup_updates_the_credential_in_place() {
    // acct-a already serves through the anchor: reconnect keeps provider and
    // deployments, replacing only the credential and attribution.
    let planned = plan(
        &anthropic_registry(),
        &join_body("anthropic", "acct-a", "usr_luca"),
    )
    .unwrap_or_else(|error| panic!("reconnect failed: {}", error.code));
    assert!(planned.updated);
    assert_eq!(planned.provider_id, "anthropic-plan-a");
    // Dedup runs before anchor resolution: a reconnect needs no anchor, so
    // matched_anchor stays empty instead of naming a peer.
    assert_eq!(planned.matched_anchor, "");
    assert!(planned.deployments.is_empty());
    assert_eq!(planned.registry.providers.len(), 1);
    assert_eq!(planned.registry.deployments.len(), 2);
    let provider = &planned.registry.providers[0];
    assert_eq!(
        provider
            .credential
            .get("access_token")
            .and_then(Json::as_str),
        Some("a-new")
    );
    assert_eq!(
        provider
            .credential
            .get("refresh_token")
            .and_then(Json::as_str),
        Some("r-new")
    );
    assert_eq!(provider.owner.as_deref(), Some("usr_luca"));
    assert_eq!(
        provider.auth_kind,
        oauth_refresh::OAUTH_REFRESH_AUTH_KIND.to_string()
    );
}

#[test]
fn inconsistent_anchor_tiers_are_a_409() {
    let mut registry = anthropic_registry();
    registry.providers.push(subscription_provider(
        "anthropic-plan-b",
        "anthropic",
        "anthropic",
        ANTHROPIC_BASE,
    ));
    // Same group as the anchor but a different priority: not one tier.
    registry.deployments.push(deployment(
        "anthropic-plan-b",
        "reasoning",
        2,
        Some("acct-b"),
    ));
    let error = plan(&registry, &join_body("anthropic", "acct-c", "luca"))
        .expect_err("split-tier peers must not anchor");
    assert_eq!(error.status, 409);
    assert_eq!(error.code, "anchor_inconsistent");
}

#[test]
fn inconsistent_anchor_params_are_a_409() {
    let mut registry = anthropic_registry();
    registry.providers.push(subscription_provider(
        "anthropic-plan-b",
        "anthropic",
        "anthropic",
        ANTHROPIC_BASE,
    ));
    let mut rogue = deployment("anthropic-plan-b", "reasoning", 1, Some("acct-b"));
    // Same tier and model but a different reasoning effort: not identical
    // params-minus-identity.
    rogue.params = object([
        ("headers", object([("originator", Json::string("pi"))])),
        ("reasoning_effort", Json::string("low")),
    ]);
    registry.deployments.push(rogue);
    let error = plan(&registry, &join_body("anthropic", "acct-c", "luca"))
        .expect_err("peers with different params must not anchor");
    assert_eq!(error.status, 409);
    assert_eq!(error.code, "anchor_inconsistent");
}

#[test]
fn provider_id_collision_gets_a_deterministic_suffix() {
    let mut registry = anthropic_registry();
    registry.providers.push(subscription_provider(
        "anthropic-plan-luca",
        "anthropic",
        "anthropic",
        ANTHROPIC_BASE,
    ));
    registry.deployments.push(deployment(
        "anthropic-plan-luca",
        "reasoning",
        1,
        Some("acct-z"),
    ));
    let planned = plan(&registry, &join_body("anthropic", "acct-b", "luca"))
        .unwrap_or_else(|error| panic!("join failed: {}", error.code));
    assert_eq!(planned.provider_id, "anthropic-plan-luca-2");
}

#[test]
fn one_account_never_serves_twice_in_a_tier() {
    let planned = plan(
        &anthropic_registry(),
        &join_body("anthropic", "acct-b", "luca"),
    )
    .unwrap_or_else(|error| panic!("join failed: {}", error.code));
    assert!(credential_lineage::validate_chat_peer_namespaces(&planned.registry).is_ok());
    // Two providers stamping the same account id in one group and priority
    // would contend with themselves for quota while looking like capacity.
    let mut conflict = anthropic_registry();
    conflict.providers.push(subscription_provider(
        "anthropic-plan-b",
        "anthropic",
        "anthropic",
        ANTHROPIC_BASE,
    ));
    conflict.deployments.push(deployment(
        "anthropic-plan-b",
        "reasoning",
        1,
        Some("acct-a"),
    ));
    assert!(credential_lineage::validate_chat_peer_namespaces(&conflict).is_err());
    // A different priority is a different tier: failover, not self-contention.
    conflict.deployments.last_mut().unwrap().priority = 3;
    assert!(credential_lineage::validate_chat_peer_namespaces(&conflict).is_ok());
}
