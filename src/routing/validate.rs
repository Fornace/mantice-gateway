use crate::*;

pub(crate) fn validate_routing_registry_non_empty(
    registry: &RoutingRegistry,
) -> Result<(), String> {
    if registry.providers.is_empty()
        || registry.deployments.is_empty()
        || registry.model_groups.is_empty()
    {
        return Err(
            "routing must keep at least one provider, deployment, and model group".to_string(),
        );
    }
    validate_routing_registry(registry)
}

pub fn validate_routing_registry(registry: &RoutingRegistry) -> Result<(), String> {
    plugin::active_plugin().validate_routing(registry)?;
    let mut provider_ids = std::collections::HashSet::new();
    for provider in &registry.providers {
        if provider.id.is_empty() || !provider_ids.insert(provider.id.as_str()) {
            return Err(format!("duplicate or empty provider id {}", provider.id));
        }
        provider_adapters::compile_models(&provider.adapters)
            .map_err(|error| format!("provider {} {error}", provider.id))?;
    }
    let mut group_names = std::collections::HashSet::new();
    for group in &registry.model_groups {
        if group.name.is_empty() || !group_names.insert(group.name.as_str()) {
            return Err(format!("duplicate or empty model group {}", group.name));
        }
    }
    let mut deployment_ids = std::collections::HashSet::new();
    for deployment in &registry.deployments {
        if deployment.id.is_empty() || !deployment_ids.insert(deployment.id.as_str()) {
            return Err(format!(
                "duplicate or empty deployment id {}",
                deployment.id
            ));
        }
        if !provider_ids.contains(deployment.provider_id.as_str()) {
            return Err(format!(
                "deployment {} references missing provider {}",
                deployment.id, deployment.provider_id
            ));
        }
        if deployment.weight == 0 {
            return Err(format!(
                "deployment {} has an invalid zero weight",
                deployment.id
            ));
        }
        if !matches!(&deployment.params, Json::Object(_)) {
            return Err(format!(
                "deployment {} params must be a JSON object",
                deployment.id
            ));
        }
        if !group_names.contains(deployment.model_group.as_str())
            && !deployment.model_group.ends_with("/*")
        {
            return Err(format!(
                "deployment {} references missing group {}",
                deployment.id, deployment.model_group
            ));
        }
    }
    // Availability is runtime state, not registry validity. Disabling the last
    // destination must remain possible without deleting a route or its contracts.
    let enabled_groups = registry
        .model_groups
        .iter()
        .filter(|group| group.enabled)
        .map(|group| group.name.as_str())
        .collect::<std::collections::HashSet<_>>();
    for (alias, target) in &registry.aliases {
        if alias.is_empty() || !group_names.contains(target.as_str()) {
            return Err(format!("alias {alias} references missing group {target}"));
        }
        if !enabled_groups.contains(target.as_str()) {
            return Err(format!(
                "alias {alias} must target an enabled group, found {target}"
            ));
        }
    }
    for (source, targets) in &registry.fallbacks {
        if !group_names.contains(source.as_str()) {
            return Err(format!("fallback source {source} is not a model group"));
        }
        let mut unique_targets = std::collections::HashSet::new();
        for target in targets {
            if !group_names.contains(target.as_str()) {
                return Err(format!(
                    "fallback {source} references missing group {target}"
                ));
            }
            if enabled_groups.contains(source.as_str()) && !enabled_groups.contains(target.as_str())
            {
                return Err(format!(
                    "enabled fallback source {source} references disabled group {target}"
                ));
            }
            if !unique_targets.insert(target.as_str()) {
                return Err(format!("fallback {source} repeats target {target}"));
            }
            if source == target {
                return Err(format!("fallback cycle includes {source}"));
            }
        }
    }
    validate_public_profiles(registry)?;
    Ok(())
}

pub(crate) fn fallback_cycle_edges(
    registry: &RoutingRegistry,
) -> std::collections::HashSet<(String, String)> {
    fn reaches(
        fallbacks: &BTreeMap<String, Vec<String>>,
        current: &str,
        target: &str,
        visited: &mut std::collections::HashSet<String>,
    ) -> bool {
        if current == target {
            return true;
        }
        if !visited.insert(current.to_string()) {
            return false;
        }
        fallbacks
            .get(current)
            .into_iter()
            .flatten()
            .any(|next| reaches(fallbacks, next, target, visited))
    }

    let mut cyclic = std::collections::HashSet::new();
    for (source, targets) in &registry.fallbacks {
        for target in targets {
            if reaches(
                &registry.fallbacks,
                target,
                source,
                &mut std::collections::HashSet::new(),
            ) {
                cyclic.insert((source.clone(), target.clone()));
            }
        }
    }
    cyclic
}

pub(crate) fn alias_group_collisions(
    registry: &RoutingRegistry,
) -> std::collections::HashSet<String> {
    let group_names = registry
        .model_groups
        .iter()
        .map(|group| group.name.clone())
        .collect::<std::collections::HashSet<_>>();
    registry
        .aliases
        .keys()
        .filter(|alias| group_names.contains(*alias))
        .cloned()
        .collect()
}

pub fn validate_routing_transition(
    current: &RoutingRegistry,
    proposed: &RoutingRegistry,
) -> Result<(), String> {
    for provider in &proposed.providers {
        if let Some(existing) = current.providers.iter().find(|p| p.id == provider.id) {
            plugin_servers::check_account_identity(existing, provider)?;
        }
    }
    let existing_cycles = fallback_cycle_edges(current);
    if let Some((source, target)) = fallback_cycle_edges(proposed)
        .difference(&existing_cycles)
        .next()
    {
        return Err(format!(
            "routing update introduces a fallback cycle through {source} and {target}"
        ));
    }
    if let Some(alias) = alias_group_collisions(proposed)
        .difference(&alias_group_collisions(current))
        .next()
    {
        return Err(format!("alias {alias} conflicts with a model group"));
    }
    Ok(())
}
