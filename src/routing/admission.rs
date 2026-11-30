//! Admission against the current registry, not a retained candidate snapshot.
use crate::inference::provider_config;
use crate::*;

pub(crate) fn candidate_enabled(
    registry: &RoutingRegistry,
    candidate: &Candidate,
    requested_model: &str,
) -> bool {
    let selected = &candidate.deployment.config;
    let config = provider_config(candidate);
    let model = effective_upstream_model(selected, requested_model);
    registry.deployments.iter().any(|deployment| {
        deployment.id == selected.id
            && deployment.enabled
            && deployment.provider_id == selected.provider_id
            && deployment.upstream_model == selected.upstream_model
            && deployment.model_group == selected.model_group
            && registry.providers.iter().any(|provider| {
                provider.id == selected.provider_id
                    && provider.enabled
                    && session_recovery::configuration(provider, deployment, &model)
                        == session_recovery::configuration(&config, selected, &model)
            })
    }) && (selected.model_group.ends_with("/*")
        || registry
            .model_groups
            .iter()
            .any(|group| group.name == candidate.group && group.enabled))
}
