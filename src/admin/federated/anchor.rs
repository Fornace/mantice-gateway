//! Anchor resolution for the federated join: find the existing subscription
//! peers for a vendor, and verify the one-tier invariant the production
//! runbook asserts before any account joins them.

use super::FederatedRequest;
use crate::*;

const NO_ANCHOR: &str = "no_anchor";
const ANCHOR_INCONSISTENT: &str = "anchor_inconsistent";

/// Per-account fields stripped when comparing or cloning peer params.
const IDENTITY_FIELDS: &[&str] = &[
    "contributor",
    "subscription_tier",
    "identity",
    "account_email",
    "billing",
    "anthropic_org_id",
    "anthropic_account_id",
    "organization_id",
    "org_id",
];

#[derive(Debug)]
pub(super) struct FederatedPlanError {
    pub(crate) status: u16,
    pub(crate) code: &'static str,
    /// Same-kind providers an anchorless join considered, as (id, billing):
    /// only the no_anchor refusal carries them.
    pub(crate) candidates: Vec<(String, String)>,
}

impl FederatedPlanError {
    /// The HTTP error body: the code plus, for no_anchor, the same-kind
    /// providers considered and rejected as anchors.
    pub(crate) fn body(&self) -> Json {
        let mut fields = vec![("error", Json::string(self.code))];
        if self.code == NO_ANCHOR {
            fields.push((
                "candidates",
                Json::Array(
                    self.candidates
                        .iter()
                        .map(|(id, billing)| {
                            object([("id", Json::string(id)), ("billing", Json::string(billing))])
                        })
                        .collect(),
                ),
            ));
        }
        object(fields)
    }
}

/// A provider is a subscription anchor peer when its account bills by
/// subscription: federated routing metadata, an oauth2_refresh credential, or
/// a Claude OAuth access token (sk-ant-oat) on an anthropic_key provider.
pub(super) fn subscription_billing(provider: &ProviderConfig, registry: &RoutingRegistry) -> bool {
    let auth_kind = provider
        .auth_kind
        .strip_suffix("_env")
        .unwrap_or(&provider.auth_kind);
    if auth_kind == oauth_refresh::OAUTH_REFRESH_AUTH_KIND {
        return true;
    }
    if auth_kind == "anthropic_key" && anthropic_oauth_credential(provider) {
        return true;
    }
    registry.deployments.iter().any(|deployment| {
        deployment.provider_id == provider.id
            && deployment
                .params
                .get("routing_metadata")
                .and_then(|metadata| metadata.get("billing"))
                .and_then(Json::as_str)
                == Some("subscription")
    })
}

/// Params with every per-account field removed: what peers of one tier must
/// agree on, and the base a new peer's params are cloned from. Empty identity
/// containers are equivalent to absent ones on legacy peers.
pub(super) fn params_minus_identity(params: &Json) -> Json {
    let mut value = params.clone();
    if let Json::Object(fields) = &mut value {
        for container in ["headers", "routing_metadata"] {
            if let Some(Json::Object(map)) = fields.get_mut(container) {
                for field in IDENTITY_FIELDS {
                    map.remove(*field);
                }
                if map.is_empty() {
                    fields.remove(container);
                }
            }
        }
    }
    value
}

fn canonical_params(params: &Json) -> String {
    params_minus_identity(params).encode()
}

/// Billing class for the no_anchor diagnostics: subscription peers anchor;
/// same-kind providers routing enabled traffic on another credential are
/// metered; the rest (no enabled deployments) are unknown.
fn billing_class(provider: &ProviderConfig, registry: &RoutingRegistry) -> &'static str {
    if subscription_billing(provider, registry) {
        "subscription"
    } else if registry
        .deployments
        .iter()
        .any(|deployment| deployment.provider_id == provider.id && deployment.enabled)
    {
        "metered"
    } else {
        "unknown"
    }
}

/// The same-kind providers an anchorless join considered, sorted by id:
/// enough to tell a metered-only vendor from a disabled or misrouted peer.
fn same_kind_candidates(
    registry: &RoutingRegistry,
    request: &FederatedRequest,
) -> Vec<(String, String)> {
    let mut candidates: Vec<(String, String)> = registry
        .providers
        .iter()
        .filter(|provider| provider.kind == request.kind)
        .map(|provider| {
            (
                provider.id.clone(),
                billing_class(provider, registry).to_string(),
            )
        })
        .collect();
    candidates.sort_by(|left, right| left.0.cmp(&right.0));
    candidates
}

/// Resolve the anchor set: enabled peers with the same kind, protocol and
/// base URL on subscription billing. Any peer can anchor the clone (they are
/// one tier by invariant); the lexicographically smallest id is deterministic
/// across reloads because persisted rows order by id.
pub(super) fn resolve_anchor(
    registry: &RoutingRegistry,
    request: &FederatedRequest,
) -> Result<(String, Vec<String>), FederatedPlanError> {
    let mut candidates: Vec<&ProviderConfig> = registry
        .providers
        .iter()
        .filter(|provider| {
            provider.enabled
                && provider.kind == request.kind
                && provider.protocol == request.protocol
                && provider.base_url == request.base_url
                && subscription_billing(provider, registry)
                && registry
                    .deployments
                    .iter()
                    .any(|deployment| deployment.provider_id == provider.id)
        })
        .collect();
    candidates.sort_by(|left, right| left.id.cmp(&right.id));
    let Some(anchor) = candidates.first() else {
        return Err(FederatedPlanError {
            status: 409,
            code: NO_ANCHOR,
            candidates: same_kind_candidates(registry, request),
        });
    };
    let ids: Vec<String> = candidates
        .iter()
        .map(|provider| provider.id.clone())
        .collect();
    let mut anchor_groups: Vec<&str> = registry
        .deployments
        .iter()
        .filter(|deployment| deployment.provider_id == anchor.id)
        .map(|deployment| deployment.model_group.as_str())
        .collect();
    anchor_groups.sort_unstable();
    anchor_groups.dedup();
    // The peers invariant, as the production runbook asserts it: per model
    // group, one tier (equal priorities) with identical model and params
    // minus per-account identity.
    for group in anchor_groups {
        let mut canonical: Option<(u64, String, String)> = None;
        for peer in registry
            .deployments
            .iter()
            .filter(|deployment| {
                deployment.enabled
                    && deployment.model_group == group
                    && ids.iter().any(|id| id == &deployment.provider_id)
            })
            .map(|deployment| {
                (
                    deployment.priority,
                    deployment.upstream_model.clone(),
                    canonical_params(&deployment.params),
                )
            })
        {
            if canonical.is_some_and(|existing| existing != peer) {
                return Err(FederatedPlanError {
                    status: 409,
                    code: ANCHOR_INCONSISTENT,
                    candidates: Vec::new(),
                });
            }
            canonical = Some(peer);
        }
    }
    Ok((anchor.id.clone(), ids))
}
