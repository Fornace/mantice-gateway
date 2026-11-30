use crate::*;

pub(crate) fn admin_reset_provider_quota(state: &AppState, provider_id: &str) -> HttpResponse {
    if !state
        .routing
        .read()
        .expect("routing lock")
        .providers
        .iter()
        .any(|provider| provider.id == provider_id)
    {
        return HttpResponse::error(404, format!("provider {provider_id} not found"));
    }
    clear_provider_circuits(state, provider_id);
    reset_response("Circuits cleared for provider.")
}

pub(crate) fn admin_reset_deployment_quota(state: &AppState, deployment_id: &str) -> HttpResponse {
    let routing = state.routing.read().expect("routing lock");
    let Some(deployment) = routing.deployments.iter().find(|d| d.id == deployment_id) else {
        return HttpResponse::error(404, format!("deployment {deployment_id} not found"));
    };
    let provider_id = deployment.provider_id.clone();
    drop(routing);
    clear_provider_circuits(state, &provider_id);
    reset_response("Circuits cleared for deployment.")
}

fn reset_response(message: &str) -> HttpResponse {
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("consumed", Json::Bool(false)),
            ("message", Json::string(message)),
        ]),
    )
}
