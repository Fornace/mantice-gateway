use super::{FederatedPlan, parse_request, plan_federated_join};

mod lanes;
use crate::*;

const ANTHROPIC_BASE: &str = "https://api.anthropic.com";

fn subscription_provider(id: &str, kind: &str, protocol: &str, base_url: &str) -> ProviderConfig {
    ProviderConfig {
        id: id.into(),
        name: format!("{id} plan"),
        kind: kind.into(),
        protocol: protocol.into(),
        base_url: base_url.into(),
        auth_kind: oauth_refresh::OAUTH_REFRESH_AUTH_KIND.into(),
        credential: object([
            ("token_url", Json::string("https://auth.example/token")),
            ("client_id", Json::string("client")),
            ("refresh_token", Json::string("r-old")),
            ("access_token", Json::string("a-old")),
        ]),
        adapters: BTreeMap::new(),
        timeout_ms: 600_000,
        enabled: true,
        plugin_id: None,
        owner: None,
    }
}

fn deployment(
    provider_id: &str,
    group: &str,
    priority: u64,
    account: Option<&str>,
) -> DeploymentConfig {
    let mut metadata = vec![("model_reviewed_at", Json::string("2026-09-08"))];
    if let Some(account) = account {
        metadata.push(("anthropic_org_id", Json::string(account)));
    }
    DeploymentConfig {
        id: format!("dep-{provider_id}-{group}"),
        provider_id: provider_id.into(),
        model_group: group.into(),
        upstream_model: "gpt-5.6-sol".into(),
        priority,
        weight: 1,
        enabled: true,
        input_cost_per_token: 0.0,
        cached_input_cost_per_token: 0.0,
        output_cost_per_token: 0.0,
        batch_pricing: None,
        idle_hours: None,
        params: object([
            ("reasoning_effort", Json::string("high")),
            ("routing_metadata", object(metadata)),
        ]),
    }
}

fn group(name: &str) -> ModelGroup {
    ModelGroup {
        name: name.into(),
        mode: "chat".into(),
        enabled: true,
        public: true,
        auto_optimize: false,
    }
}

fn anthropic_registry() -> RoutingRegistry {
    RoutingRegistry {
        providers: vec![subscription_provider(
            "anthropic-plan-a",
            "anthropic",
            "anthropic",
            ANTHROPIC_BASE,
        )],
        deployments: vec![
            deployment("anthropic-plan-a", "reasoning", 1, Some("acct-a")),
            deployment("anthropic-plan-a", "fast", 1, Some("acct-a")),
        ],
        model_groups: vec![group("reasoning"), group("fast")],
        aliases: BTreeMap::new(),
        fallbacks: BTreeMap::new(),
    }
}

fn join_body(kind: &str, identity: &str, contributor: &str) -> Vec<u8> {
    format!(
        r#"{{"kind":"{kind}","credential":{{"token_url":"https://auth.example/token","client_id":"client","refresh_token":"r-new","access_token":"a-new","expires_at":1000,"issued_at":500}},"account":{{"identity":"{identity}","tier":"pro","contributor":"{contributor}"}}}}"#
    )
    .into_bytes()
}

fn parse(body: &[u8]) -> super::FederatedRequest {
    match parse_request(body) {
        Ok(request) => request,
        Err(_) => panic!("valid join body was rejected"),
    }
}

fn plan(
    registry: &RoutingRegistry,
    body: &[u8],
) -> Result<FederatedPlan, super::FederatedPlanError> {
    let mut request = parse(body);
    // Planner fixtures start after profile verification, with a known identity.
    if let Json::Object(fields) = &mut request.credential {
        fields.insert("anthropic_org_id".into(), Json::string(&request.identity));
    }
    plan_federated_join(registry, &request)
}

#[test]
fn anchor_found_clones_the_full_deployment_set() {
    let planned = plan(
        &anthropic_registry(),
        &join_body("anthropic", "acct-b", "usr_luca"),
    )
    .unwrap_or_else(|error| panic!("join failed: {}", error.code));
    assert!(!planned.updated);
    assert_eq!(planned.provider_id, "anthropic-plan-usr-luca");
    assert_eq!(planned.matched_anchor, "anthropic-plan-a");
    assert_eq!(planned.deployments.len(), 2);
    for deployment in &planned.deployments {
        assert_eq!(
            (
                deployment.weight,
                deployment.priority,
                deployment.upstream_model.as_str()
            ),
            (1, 1, "gpt-5.6-sol")
        );
        assert!(deployment.id.starts_with("dep-anthropic-plan-usr-luca-"));
        let metadata = deployment.params.get("routing_metadata").unwrap();
        assert_eq!(
            (
                metadata.get("billing").and_then(Json::as_str),
                metadata.get("subscription_tier").and_then(Json::as_str),
                metadata.get("contributor").and_then(Json::as_str),
            ),
            (Some("subscription"), Some("pro"), Some("usr_luca"))
        );
        // Anchor metadata that is not per-account identity survives the clone.
        assert_eq!(
            metadata.get("model_reviewed_at").and_then(Json::as_str),
            Some("2026-09-08")
        );
        assert_eq!(
            deployment
                .params
                .get("reasoning_effort")
                .and_then(Json::as_str),
            Some("high")
        );
    }
    assert_eq!(planned.registry.providers.len(), 2);
    assert_eq!(planned.registry.deployments.len(), 4);
    let provider = planned
        .registry
        .providers
        .iter()
        .find(|provider| provider.id == "anthropic-plan-usr-luca")
        .unwrap();
    assert_eq!(provider.auth_kind, oauth_refresh::OAUTH_REFRESH_AUTH_KIND);
    assert_eq!(provider.owner.as_deref(), Some("usr_luca"));
    assert_eq!((provider.timeout_ms, provider.enabled), (600_000, true));
    assert_eq!(
        provider
            .credential
            .get("anthropic_org_id")
            .and_then(Json::as_str),
        Some("acct-b")
    );
}

#[test]
fn disabled_anchor_deployment_clones_disabled() {
    // A retired anchor destination must stay retired in the clone: the join
    // carries the anchor's enabled state instead of re-enabling it.
    let mut registry = anthropic_registry();
    registry.deployments[1].enabled = false;
    let planned = plan(&registry, &join_body("anthropic", "acct-b", "usr_luca"))
        .unwrap_or_else(|error| panic!("join failed: {}", error.code));
    let clone = |group: &str| {
        planned
            .deployments
            .iter()
            .find(|deployment| deployment.model_group == group)
            .unwrap_or_else(|| panic!("no clone for {group}"))
    };
    assert!(clone("reasoning").enabled);
    assert!(!clone("fast").enabled);
}

#[test]
fn reconnect_updates_in_place_when_the_anchor_set_is_gone() {
    // The only peer is disabled, so nothing can anchor; the account it
    // serves is still reconnecting, and no_anchor must not block the
    // same-identity credential refresh.
    let mut registry = anthropic_registry();
    registry.providers[0].enabled = false;
    let planned = plan(&registry, &join_body("anthropic", "acct-a", "usr_luca"))
        .unwrap_or_else(|error| panic!("reconnect failed: {}", error.code));
    assert!(planned.updated);
    assert_eq!(planned.provider_id, "anthropic-plan-a");
    assert_eq!(planned.matched_anchor, "");
    let provider = &planned.registry.providers[0];
    assert_eq!(
        provider
            .credential
            .get("access_token")
            .and_then(Json::as_str),
        Some("a-new")
    );
}

#[test]
fn reconnect_restamps_tier_and_contributor() {
    // The deployment metadata names the account: a reconnect reporting a
    // new tier or contributor restamps it on the existing deployments.
    let mut registry = anthropic_registry();
    for deployment in &mut registry.deployments {
        let metadata = deployment.params.get_mut("routing_metadata").unwrap();
        if let Json::Object(map) = metadata {
            map.insert("subscription_tier".into(), Json::string("team"));
            map.insert("contributor".into(), Json::string("usr_old"));
        }
    }
    let planned = plan(&registry, &join_body("anthropic", "acct-a", "usr_new"))
        .unwrap_or_else(|error| panic!("reconnect failed: {}", error.code));
    assert!(planned.updated);
    assert_eq!(planned.registry.deployments.len(), 2);
    for deployment in &planned.registry.deployments {
        let metadata = deployment.params.get("routing_metadata").unwrap();
        assert_eq!(
            (
                metadata.get("subscription_tier").and_then(Json::as_str),
                metadata.get("contributor").and_then(Json::as_str),
            ),
            (Some("pro"), Some("usr_new")),
            "deployment {}",
            deployment.id
        );
    }
}

#[test]
fn unknown_kind_and_missing_fields_are_rejected() {
    assert!(parse_request(br#"{"kind":"deepseek"}"#).is_err());
    for body in [
        br#"{"kind":"anthropic","credential":{"client_id":"c"},"account":{"identity":"a","tier":"pro","contributor":"luca"}}"#.as_slice(),
        br#"{"kind":"anthropic","credential":{"token_url":"u","client_id":"c","refresh_token":"r","access_token":"a"}}"#.as_slice(),
    ] {
        assert!(parse_request(body).is_err());
    }
}
