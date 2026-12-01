use crate::*;

pub(crate) fn admin_reset_routing(state: &AppState, body: &[u8]) -> HttpResponse {
    let value = match Json::parse(body) {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(400, format!("invalid routing JSON: {error}")),
    };
    let if_revision = match value.get("if_revision") {
        Some(Json::String(value)) if !value.is_empty() => Some(value.as_str()),
        Some(_) => return HttpResponse::error(400, "if_revision must be a non-empty string"),
        None => None,
    };
    let auto_version_bump = match value.get(SETTING_AUTO_BUMP) {
        Some(Json::Bool(flag)) => Some(*flag),
        Some(_) => return HttpResponse::error(400, "auto_version_bump must be a boolean"),
        None => None,
    };
    let mut registry = match routing_registry_from_json(&value) {
        Ok(registry) => registry,
        Err(error) => return HttpResponse::error(400, error),
    };
    let _update = state.routing_update.lock().expect("routing update lock");
    if !state.generation.control_writes_enabled() {
        return HttpResponse::error(503, "control-plane writes frozen for deploy handoff");
    }
    let current = state.routing.read().expect("routing lock");
    let current_revision = routing_revision(&current);
    if let Some(expected) = if_revision
        && !constant_time_eq(expected, &current_revision)
    {
        return HttpResponse::error(
            409,
            format!(
                "routing changed while you were editing; current revision is {current_revision}"
            ),
        );
    }
    preserve_registry_credentials(&mut registry, &current);
    if let Err(error) = validate_routing_registry(&registry) {
        return HttpResponse::error(400, error);
    }
    if let Err(error) = validate_routing_transition(&current, &registry) {
        return HttpResponse::error(400, error);
    }
    drop(current);
    if let Err(error) = state
        .db
        .replace_routing_and_setting(&registry, auto_version_bump)
    {
        return HttpResponse::error(500, error);
    }
    // Serve what a restart would load, not what was posted. The two are not
    // always byte-identical after a store-and-reparse, and the difference has
    // teeth: the blue-green switch refuses to hand over unless the live slot
    // and the candidate report the same routing revision, and the candidate
    // always boots from the database. So a registry held only in the shape it
    // arrived in silently blocks every deploy until someone restarts the
    // gateway — four deploys rolled back on 2026-09-05 before that connection
    // was made. Reloading here keeps the live fingerprint equal to the stored
    // one by construction.
    let registry = match state.db.load_routing() {
        Ok(reloaded) => reloaded,
        Err(error) => return HttpResponse::error(500, error),
    };
    let compatibility_profiles = public_profile_report(&registry);
    apply_routing_snapshot(state, registry.clone());
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("revision", Json::string(routing_revision(&registry))),
            ("providers", Json::number(registry.providers.len())),
            ("deployments", Json::number(registry.deployments.len())),
            ("model_groups", Json::number(registry.model_groups.len())),
            ("aliases", Json::number(registry.aliases.len())),
            ("compatibility_profiles", compatibility_profiles),
        ]),
    )
}
