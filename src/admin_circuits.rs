use super::*;

pub(super) fn admin_route_circuits(state: &AppState) -> HttpResponse {
    let observed_at = unix_seconds();
    let registry = state.routing.read().expect("routing lock");
    let circuits = state.route_circuits.lock().expect("route circuits lock");
    let mut entries = circuits.iter().collect::<Vec<_>>();
    entries.sort_by(|(left_key, left), (right_key, right)| {
        let left_active = left.probe_inflight || left.open_until > observed_at;
        let right_active = right.probe_inflight || right.open_until > observed_at;
        right_active
            .cmp(&left_active)
            .then_with(|| left_key.cmp(right_key))
    });
    let data = entries
        .into_iter()
        .map(|((provider_id, upstream_model), circuit)| {
            let mut deployment_ids = std::collections::BTreeSet::new();
            let mut affected_routes = std::collections::BTreeSet::new();
            for deployment in registry
                .deployments
                .iter()
                .filter(|deployment| deployment.provider_id == *provider_id)
            {
                let mut public_routes = registry
                    .model_groups
                    .iter()
                    .filter(|group| {
                        group.name == deployment.model_group && group.public && group.enabled
                    })
                    .map(|group| group.name.clone())
                    .chain(
                        registry
                            .aliases
                            .iter()
                            .filter(|(_, target)| **target == deployment.model_group)
                            .map(|(alias, _)| alias.clone()),
                    )
                    .collect::<Vec<_>>();
                public_routes.sort();
                let exact_model = deployment.upstream_model == *upstream_model;
                let matching_routes = public_routes
                    .into_iter()
                    .filter(|route| {
                        exact_model
                            || (deployment.upstream_model == "*"
                                && effective_upstream_model(deployment, route) == *upstream_model)
                    })
                    .collect::<Vec<_>>();
                if exact_model || !matching_routes.is_empty() {
                    deployment_ids.insert(deployment.id.clone());
                    affected_routes.extend(matching_routes);
                }
            }
            let circuit_state = if circuit.probe_inflight {
                "half_open"
            } else if circuit.open_until > observed_at {
                "open"
            } else {
                "probe_ready"
            };
            object([
                ("provider_id", Json::string(provider_id)),
                ("upstream_model", Json::string(upstream_model)),
                (
                    "deployment_ids",
                    Json::Array(deployment_ids.iter().map(Json::string).collect()),
                ),
                (
                    "affected_routes",
                    Json::Array(affected_routes.iter().map(Json::string).collect()),
                ),
                ("state", Json::string(circuit_state)),
                ("probe_inflight", Json::Bool(circuit.probe_inflight)),
                ("failure_count", Json::number(circuit.failures)),
                // Preserve the original coarse admin field for existing UI/API
                // consumers; `failure_class` is the new recovery contract.
                (
                    "failure_kind",
                    Json::string(if circuit.last_status == 0 {
                        "transport"
                    } else {
                        "http"
                    }),
                ),
                (
                    "failure_class",
                    Json::string(circuit.failure_class.as_str()),
                ),
                (
                    "http_status",
                    if circuit.last_status == 0 {
                        Json::Null
                    } else {
                        Json::number(circuit.last_status)
                    },
                ),
                // `reason` stays the verbatim upstream body: it is the evidence
                // and must never be paraphrased away. `diagnosis` is the same
                // bytes read for us -- what failed, whether waiting helps, and
                // when the provider says it comes back.
                ("reason", Json::string(&circuit.last_error)),
                (
                    "diagnosis",
                    diagnose(circuit.last_status, &circuit.last_error, None, observed_at)
                        .to_json(observed_at),
                ),
                ("updated_at", Json::number(circuit.updated_at)),
                ("expires_at", Json::number(circuit.open_until)),
                (
                    "recovery_at",
                    circuit.recovery_at.map(Json::number).unwrap_or(Json::Null),
                ),
                (
                    "remaining_seconds",
                    Json::number(circuit.open_until.saturating_sub(observed_at)),
                ),
            ])
        })
        .collect();
    HttpResponse::json(
        200,
        object([
            ("observed_at", Json::number(observed_at)),
            (
                "minimum_ttl_seconds",
                Json::number(MIN_ROUTE_FAILURE_TTL_SECONDS),
            ),
            (
                "configured_ttl_seconds",
                Json::number(state.route_failure_ttl),
            ),
            (
                "throttle_ttl_seconds",
                Json::number(state.route_throttle_ttl),
            ),
            ("data", Json::Array(data)),
        ]),
    )
}

pub(super) fn admin_clear_route_circuits(state: &AppState) -> HttpResponse {
    let mut circuits = state.route_circuits.lock().expect("route circuits lock");
    let cleared = circuits.drain().collect::<Vec<_>>();
    drop(circuits);
    for (key, circuit) in &cleared {
        state.circuit_writer.close(key, circuit);
    }
    if !cleared.is_empty() {
        emit_circuit_change(state);
    }
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("cleared", Json::number(cleared.len())),
        ]),
    )
}
