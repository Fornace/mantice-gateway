//! Account namespaces for federated Anthropic providers.
use crate::*;

pub(crate) fn credential_account_identity(provider: &ProviderConfig) -> Option<String> {
    if let Some(id) = plugin::active_plugin().account_identity(provider, None) {
        return Some(id);
    }
    let credential = |names: &[&str]| {
        names.iter().find_map(|name| {
            credential_string(&provider.credential, name).filter(|value| !value.is_empty())
        })
    };
    match provider.kind.as_str() {
        "anthropic" => {
            let organization = credential(&["anthropic_org_id", "organization_id", "org_id"])?;
            Some(match credential(&["anthropic_account_id"]) {
                Some(account) => format!("{organization}:{account}"),
                None => organization, // Legacy namespace until its live profile is verified.
            })
        }
        _ => None,
    }
}

/// The upstream account one chat deployment serves, when the provider carries
/// a per-account identity. Subscription OAuth accounts are quota-bearing
/// namespaces: the load balancer may spread requests over several of them in
/// one tier, but never twice over the same one.
pub(crate) fn deployment_account_identity(
    provider: &ProviderConfig,
    deployment: &DeploymentConfig,
) -> Option<String> {
    if let Some(id) = plugin::active_plugin().account_identity(provider, Some(deployment)) {
        return Some(id);
    }
    let metadata = |names: &[&str]| {
        names.iter().find_map(|name| {
            deployment
                .params
                .get("routing_metadata")
                .and_then(|metadata| metadata.get(name))
                .and_then(Json::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
    };
    match provider.kind.as_str() {
        "anthropic" => credential_account_identity(provider)
            .or_else(|| metadata(&["anthropic_org_id", "organization_id", "org_id", "identity"])),
        _ => None,
    }
    .or_else(|| credential_account_identity(provider))
}

pub(crate) fn validate_chat_peer_namespaces(registry: &RoutingRegistry) -> Result<(), String> {
    let mut seen: HashMap<(String, u64), HashMap<String, String>> = HashMap::new();
    for deployment in registry
        .deployments
        .iter()
        .filter(|deployment| deployment.enabled)
    {
        let Some(provider) = registry
            .providers
            .iter()
            .find(|provider| provider.id == deployment.provider_id)
        else {
            continue;
        };
        let Some(identity) = deployment_account_identity(provider, deployment) else {
            continue;
        };
        let tier = seen
            .entry((deployment.model_group.clone(), deployment.priority))
            .or_default();
        if let Some(owner) = tier.get(&identity)
            && *owner != provider.id
        {
            return Err(format!(
                "model group {} priority {} serves account {identity} through both {owner} and {}",
                deployment.model_group, deployment.priority, provider.id
            ));
        }
        tier.insert(identity, provider.id.clone());
    }
    Ok(())
}
