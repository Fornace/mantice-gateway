use crate::*;

/// A diagnostic observes the same provider/model failure as normal inference.
/// Bind settlement to its starting configuration and generation, so an old
/// request cannot erase a newer failure or validate replacement credentials.
pub(super) fn settle(
    state: &AppState,
    config: &ProviderConfig,
    deployment: &DeploymentConfig,
    generation: u64,
    status: u16,
    passed: bool,
    raw: &str,
) {
    let _update = state.routing_update.lock().expect("routing update lock");
    let routing = state.routing.read().expect("routing lock");
    if !routing.providers.iter().any(|current| {
        current.id == config.id && provider_to_json(current) == provider_to_json(config)
    }) || !routing.deployments.iter().any(|current| {
        current.id == deployment.id && deployment_to_json(current) == deployment_to_json(deployment)
    }) {
        return;
    }
    let key = (config.id.clone(), deployment.upstream_model.clone());
    let mut circuits = state.route_circuits.lock().expect("route circuits lock");
    if !route_failure_generation_is_current(&circuits, &key, generation) {
        return;
    }
    if passed {
        let closed = circuits.remove(&key);
        drop(circuits);
        if let Some(circuit) = closed {
            state.circuit_writer.close(&key, &circuit);
            emit_circuit_change(state);
        }
    } else {
        drop(circuits);
        let failure_status = if (200..300).contains(&status) {
            502
        } else {
            status
        };
        open_route_circuit(
            state,
            &key,
            generation,
            failure_status,
            raw,
            None,
            CircuitTrigger {
                token_hash: None,
                request_id: "provider-recovery",
                deployment_id: &deployment.id,
                requested_model: &deployment.model_group,
                attempt: 1,
                failover_depth: 0,
                transport_code: 0,
                reason: "provider_recovery_failed",
            },
        );
    }
}
