//! Federated Claude account enrollment. Resolve the existing subscription peers
//! (the anchor set), verify
//! their one-tier invariant, then clone the anchor's whole deployment set for the
//! new account at weight 1 beside them. It never creates groups, providers without
//! an anchor, or deployments in groups the anchor does not serve.

use crate::*;

mod anchor;
mod anthropic;
mod request;
#[cfg(test)]
mod tests;
use anchor::{FederatedPlanError, params_minus_identity, resolve_anchor, subscription_billing};
use request::parse_request;

pub(crate) const IDENTITY_CONFLICT: &str = "identity_conflict";

pub(crate) struct FederatedRequest {
    kind: String,
    protocol: String,
    base_url: String,
    credential: Json,
    identity: String,
    email: Option<String>,
    tier: String,
    contributor: String,
}

#[derive(Debug)]
pub(crate) struct FederatedPlan {
    pub(crate) provider_id: String,
    pub(crate) matched_anchor: String,
    pub(crate) updated: bool,
    pub(crate) registry: RoutingRegistry,
    /// Deployments created for a new provider; empty on in-place updates.
    pub(crate) deployments: Vec<DeploymentConfig>,
}

/// The account a provider serves, for dedup: the per-deployment identity when
/// stamped, else the credential namespace (see credential_lineage).
fn provider_identity(registry: &RoutingRegistry, provider: &ProviderConfig) -> Option<String> {
    registry
        .deployments
        .iter()
        .filter(|deployment| deployment.provider_id == provider.id)
        .find_map(|deployment| {
            credential_lineage::deployment_account_identity(provider, deployment)
        })
        .or_else(|| credential_lineage::credential_account_identity(provider))
}

fn slug(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let mut dash = false;
    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            output.push(character.to_ascii_lowercase());
            dash = false;
        } else if !dash && !output.is_empty() {
            output.push('-');
            dash = true;
        }
    }
    while output.ends_with('-') {
        output.pop();
    }
    output
}

/// Restamp the account's tier and contributor on its deployments: the
/// routing metadata names the account, so a reconnect reporting a new tier
/// or contributor updates it in place instead of drifting.
fn restamp_account_metadata(
    registry: &mut RoutingRegistry,
    provider_id: &str,
    request: &FederatedRequest,
) {
    for deployment in registry
        .deployments
        .iter_mut()
        .filter(|deployment| deployment.provider_id == provider_id)
    {
        let map = match deployment.params.get_mut("routing_metadata") {
            Some(Json::Object(map)) => map,
            _ => continue,
        };
        for (key, value) in [
            ("subscription_tier", &request.tier),
            ("contributor", &request.contributor),
        ] {
            if map.get(key).and_then(Json::as_str) != Some(value.as_str()) {
                map.insert(key.into(), Json::string(value.clone()));
            }
        }
    }
}

fn plan_federated_join(
    registry: &RoutingRegistry,
    request: &FederatedRequest,
) -> Result<FederatedPlan, FederatedPlanError> {
    // Dedup runs before anchor resolution: reconnecting an existing account
    // is a credential refresh and must not depend on the anchor set
    // surviving, so no_anchor can never block it. Only a same-lane
    // subscription peer qualifies: a metered provider naming the same
    // account falls through to the anchor join, where the namespace guard
    // turns same-tier collisions into the identity_conflict 409.
    if let Some(existing) = registry
        .providers
        .iter()
        .find(|provider| {
            provider.kind == request.kind
                && provider.protocol == request.protocol
                && provider.base_url == request.base_url
                && subscription_billing(provider, registry)
                && provider_identity(registry, provider).as_deref() == Some(&request.identity)
        })
        .map(|provider| provider.id.clone())
    {
        let mut updated = registry.clone();
        let provider = updated
            .providers
            .iter_mut()
            .find(|provider| provider.id == existing)
            .expect("dedup target exists");
        provider.auth_kind = oauth_refresh::OAUTH_REFRESH_AUTH_KIND.to_string();
        provider.credential = request.credential.clone();
        provider.owner = Some(request.contributor.clone());
        restamp_account_metadata(&mut updated, &existing, request);
        return Ok(FederatedPlan {
            provider_id: existing,
            matched_anchor: String::new(),
            updated: true,
            registry: updated,
            deployments: Vec::new(),
        });
    }
    let (anchor_id, _peer_ids) = resolve_anchor(registry, request)?;
    let anchor = registry
        .providers
        .iter()
        .find(|provider| provider.id == anchor_id)
        .expect("anchor exists");
    let suffix = {
        let contributor = slug(&request.contributor);
        if contributor.is_empty() {
            slug(&request.identity)
        } else {
            contributor
        }
    };
    if suffix.is_empty() {
        return Err(FederatedPlanError {
            status: 400,
            code: "invalid_contributor",
            candidates: Vec::new(),
        });
    }
    let base_id = format!("{}-plan-{}", request.kind, suffix);
    let mut provider_id = base_id.clone();
    let mut attempt = 1;
    while registry
        .providers
        .iter()
        .any(|provider| provider.id == provider_id)
    {
        attempt += 1;
        provider_id = format!("{base_id}-{attempt}");
    }
    let provider = ProviderConfig {
        id: provider_id.clone(),
        name: format!("{} Plan {}", request.kind, request.contributor),
        kind: request.kind.clone(),
        protocol: request.protocol.clone(),
        base_url: request.base_url.clone(),
        auth_kind: oauth_refresh::OAUTH_REFRESH_AUTH_KIND.to_string(),
        credential: request.credential.clone(),
        adapters: anchor.adapters.clone(),
        timeout_ms: anchor.timeout_ms,
        enabled: true,
        plugin_id: None,
        owner: Some(request.contributor.clone()),
    };
    let mut taken_ids: std::collections::HashSet<String> = registry
        .deployments
        .iter()
        .map(|deployment| deployment.id.clone())
        .collect();
    let mut deployments = Vec::new();
    for anchor_deployment in registry
        .deployments
        .iter()
        .filter(|deployment| deployment.provider_id == anchor.id)
    {
        let mut params = params_minus_identity(&anchor_deployment.params);
        let mut metadata = params
            .get("routing_metadata")
            .cloned()
            .unwrap_or_else(|| Json::Object(Json::object()));
        if let Json::Object(map) = &mut metadata {
            map.insert("billing".into(), Json::string("subscription"));
            map.insert("subscription_tier".into(), Json::string(&request.tier));
            map.insert("contributor".into(), Json::string(&request.contributor));
        }
        if let Json::Object(map) = &mut params {
            map.insert("routing_metadata".into(), metadata);
        }
        let base = format!(
            "dep-{}-{}",
            provider_id,
            slug(&anchor_deployment.model_group)
        );
        let mut id = base.clone();
        let mut attempt = 1;
        while taken_ids.contains(&id) {
            attempt += 1;
            id = format!("{base}-{attempt}");
        }
        taken_ids.insert(id.clone());
        deployments.push(DeploymentConfig {
            id,
            provider_id: provider_id.clone(),
            model_group: anchor_deployment.model_group.clone(),
            upstream_model: anchor_deployment.upstream_model.clone(),
            priority: anchor_deployment.priority,
            weight: 1,
            input_cost_per_token: anchor_deployment.input_cost_per_token,
            cached_input_cost_per_token: anchor_deployment.cached_input_cost_per_token,
            output_cost_per_token: anchor_deployment.output_cost_per_token,
            batch_pricing: anchor_deployment.batch_pricing,
            idle_hours: anchor_deployment.idle_hours.clone(),
            enabled: anchor_deployment.enabled,
            params,
        });
    }
    let mut planned = registry.clone();
    planned.providers.push(provider);
    planned.deployments.extend(deployments.clone());
    Ok(FederatedPlan {
        provider_id,
        matched_anchor: anchor_id,
        updated: false,
        registry: planned,
        deployments,
    })
}

pub(crate) fn admin_federated_join(state: &AppState, body: &[u8]) -> HttpResponse {
    if let Some(response) = plugin::active_plugin().federated_join(state, body) {
        return response;
    }
    let mut request = match parse_request(body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    if let Err(response) = anthropic::verify_request(&mut request, state.upstream_http_limits) {
        return response;
    }
    let _update = state.routing_update.lock().expect("routing update lock");
    let current = state.routing.read().expect("routing lock").clone();
    let mut normalized = current.clone();
    if let Err(response) =
        anthropic::normalize_legacy(&mut normalized, &request, state.upstream_http_limits)
    {
        return response;
    }
    let plan = match plan_federated_join(&normalized, &request) {
        Ok(plan) => plan,
        Err(error) => return HttpResponse::json(error.status, error.body()),
    };
    if let Err(error) = validate_routing_registry(&plan.registry) {
        return HttpResponse::error(400, error);
    }
    if let Err(error) = validate_routing_transition(&current, &plan.registry) {
        return HttpResponse::error(400, error);
    }
    if let Err(error) = crate::credential_lineage::validate_chat_peer_namespaces(&plan.registry) {
        return HttpResponse::json(
            409,
            object([
                ("error", Json::string(IDENTITY_CONFLICT)),
                ("message", Json::string(error)),
            ]),
        );
    }
    if let Err(response) = persist_registry(state, &plan.registry) {
        return response;
    }
    let mut fields = vec![
        ("provider_id", Json::string(&plan.provider_id)),
        ("matched_anchor", Json::string(&plan.matched_anchor)),
        ("updated", Json::Bool(plan.updated)),
    ];
    fields.push((
        "account",
        object([
            ("identity", Json::string(&request.identity)),
            (
                "email",
                Json::string(request.email.as_deref().expect("verified Claude email")),
            ),
            ("tier", Json::string(&request.tier)),
        ]),
    ));
    if !plan.updated {
        fields.push((
            "deployments",
            Json::Array(
                plan.deployments
                    .iter()
                    .map(|deployment| {
                        object([
                            ("id", Json::string(&deployment.id)),
                            ("model_group", Json::string(&deployment.model_group)),
                            ("priority", Json::number(deployment.priority)),
                            ("upstream_model", Json::string(&deployment.upstream_model)),
                            ("weight", Json::number(deployment.weight)),
                        ])
                    })
                    .collect(),
            ),
        ));
    }
    HttpResponse::json(200, object(fields))
}
