use crate::*;

pub(crate) fn reload_routing(state: &AppState) -> Result<(), String> {
    let routing = load_required_routing(&state.db, state.allow_fresh_install)?;
    apply_routing_snapshot(state, routing);
    Ok(())
}
pub fn apply_routing_snapshot(state: &AppState, routing: RoutingRegistry) {
    let changed = routing_revision(&state.routing.read().expect("routing lock"))
        != routing_revision(&routing);
    let old = state.providers.read().expect("providers lock");
    let mut health_by_id = HashMap::new();
    for provider in old.iter() {
        let id = provider
            .config
            .read()
            .expect("provider config lock")
            .id
            .clone();
        health_by_id.insert(id, Arc::clone(&provider.health));
    }
    drop(old);
    *state.providers.write().expect("providers lock") = routing
        .providers
        .iter()
        .cloned()
        .map(|config| {
            let health = health_by_id.remove(&config.id).unwrap_or_default();
            let compiled_adapters = provider_adapters::compile_models(&config.adapters)
                .expect("validated provider adapters");
            Arc::new(Provider {
                config: RwLock::new(config),
                compiled_adapters,
                health,
            })
        })
        .collect();
    let old_deployments = state.deployments.read().expect("deployments lock");
    let mut deployment_health = HashMap::new();
    for deployment in old_deployments.iter() {
        deployment_health.insert(deployment.config.id.clone(), Arc::clone(&deployment.health));
    }
    drop(old_deployments);
    *state.deployments.write().expect("deployments lock") = routing
        .deployments
        .iter()
        .cloned()
        .map(|config| {
            let health = deployment_health.remove(&config.id).unwrap_or_default();
            Arc::new(Deployment { config, health })
        })
        .collect();
    plugin::active_plugin().on_routing_reload(state, &routing);
    *state.routing.write().expect("routing lock") = routing;
    mark_catalog_generated();
    if changed {
        state.live_events.emit(live_events::LiveEvent::request(
            "routing_changed",
            "",
            "",
            "routing_changed",
        ));
    }
}
