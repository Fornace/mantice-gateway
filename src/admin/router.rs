use crate::*;

pub(crate) fn handle_admin(
    state: &Arc<AppState>,
    request: HttpRequest,
    path: &str,
) -> HttpResponse {
    if let Some(response) = deploy_quiesce::handle(state, &request.method, path) {
        return response;
    }
    if path == "/admin/favilla/connect-link" {
        return match request.method.as_str() {
            "POST" => favilla_connect::handle_create_link(state, &request),
            _ => HttpResponse::error(405, "method not allowed"),
        };
    }
    if request.method != "GET" && !state.generation.control_writes_enabled() {
        return HttpResponse::error(503, "control-plane writes frozen for deploy handoff");
    }
    if let Some(response) = live_events::incidents::handle(state, &request, path) {
        return response;
    }
    if let Some(response) = admin_inject::handle(state, &request, path) {
        return response;
    }
    if let Some(response) = provider_adapter_admin::handle(state, &request, path) {
        return response;
    }
    if let Some(response) = provider_probe_admin::handle(state, &request, path) {
        return response;
    }
    if let Some(response) = plugin::active_plugin().handle_admin(state, &request, path) {
        return response;
    }
    if let Some(response) = admin_benchmarks::handle(state, &request, path) {
        return response;
    }
    if request.method == "POST"
        && let Some(provider_id) = path
            .strip_prefix("/admin/providers/")
            .and_then(|value| value.strip_suffix("/discover"))
    {
        return admin_discover_provider(state, provider_id);
    }
    if request.method == "POST"
        && let Some(provider_id) = path
            .strip_prefix("/admin/providers/")
            .and_then(|value| value.strip_suffix("/reset-quota"))
    {
        return admin_reset_provider_quota(state, provider_id);
    }
    if request.method == "POST"
        && let Some(deployment_id) = path
            .strip_prefix("/admin/deployments/")
            .and_then(|value| value.strip_suffix("/reset-quota"))
    {
        return admin_reset_deployment_quota(state, deployment_id);
    }
    if let Some(user_id) = path.strip_prefix("/admin/users/")
        && !user_id.contains('/')
    {
        return match request.method.as_str() {
            "PATCH" => admin_tokens::admin_update_user(state, user_id, &request.body),
            "DELETE" => admin_tokens::admin_delete_user(state, user_id),
            _ => HttpResponse::error(405, "method not allowed"),
        };
    }
    if request.method == "POST"
        && let Some(provider_id) = path
            .strip_prefix("/admin/providers/")
            .and_then(|value| value.strip_suffix("/probe"))
    {
        return admin_probe_provider_update(state, provider_id, &request.body);
    }
    if matches!(request.method.as_str(), "PATCH" | "DELETE")
        && let Some(provider_id) = path.strip_prefix("/admin/providers/")
        && !provider_id.contains('/')
    {
        return match request.method.as_str() {
            "PATCH" => admin_update_provider(state, provider_id, &request.body),
            "DELETE" => admin_delete_provider(state, provider_id),
            _ => unreachable!("method guard"),
        };
    }
    if let Some(token_hash) = path.strip_prefix("/admin/tokens/") {
        return match request.method.as_str() {
            "PATCH" => admin_tokens::admin_update_token(state, token_hash, &request.body),
            "DELETE" => admin_tokens::admin_delete_token(state, token_hash),
            _ => HttpResponse::error(405, "method not allowed"),
        };
    }
    if let Some(group_id) = path.strip_prefix("/admin/groups/") {
        return match request.method.as_str() {
            "GET" => admin_groups::admin_get_group(state, group_id),
            "PATCH" => admin_groups::admin_update_group(state, group_id, &request.body),
            "DELETE" => admin_groups::admin_delete_group(state, group_id),
            _ => HttpResponse::error(405, "method not allowed"),
        };
    }
    match (request.method.as_str(), path) {
        ("GET", "/admin/live-events") => live_event_snapshot_response(
            &state.live_events,
            live_event_cursor(&request, &state.live_events),
        ),
        ("GET", "/admin/routing") => admin_routing_with_settings(state),
        ("GET", "/admin/route-circuits") => admin_route_circuits(state),
        ("POST", "/admin/route-circuits/clear") => admin_clear_route_circuits(state),
        (_, "/admin/route-circuits/clear") => {
            let mut response = HttpResponse::error(405, "method not allowed");
            response
                .headers
                .push(("Allow".to_string(), "POST".to_string()));
            response
        }
        ("POST", "/admin/routing/reset") => admin_reset_routing(state, &request.body),
        ("POST", "/admin/model-intelligence/run") => model_intelligence_admin_run(state),
        ("GET", "/admin/model-intelligence") => model_intelligence_admin_status(state),
        ("GET", "/admin/providers") => admin_list_providers(state),
        ("POST", "/admin/providers/federated") => admin_federated_join(state, &request.body),
        (_, "/admin/providers/federated") => HttpResponse::error(405, "method not allowed"),
        ("POST", "/admin/providers/probe") => admin_probe_provider(state, &request.body),
        ("POST", "/admin/providers") => admin_create_provider(state, &request.body),
        ("POST", "/admin/providers/discover") => admin_discover(state),
        ("GET", "/admin/discovery") => admin_discovery_inventory(state),
        ("GET", "/admin/model-cards") => HttpResponse::json(200, model_cards_response(state)),
        ("POST", "/admin/users") => admin_create_user(state, &request.body),
        ("GET", "/admin/users") => admin_users::admin_users(state, &request),
        ("GET", "/admin/groups") => admin_groups::admin_list_groups(state),
        ("POST", "/admin/groups") => admin_groups::admin_create_group(state, &request.body),
        ("GET", "/admin/tokens") => admin_list_tokens(state),
        ("POST", "/admin/tokens") => admin_create_token(state, &request),
        ("GET", "/admin/stats") => admin_stats(state),
        ("GET", "/admin/stats/range") => admin_stats_range(state, &request),
        ("POST", "/admin/benchmarks/pace") => {
            let mut body =
                Json::parse(&request.body).unwrap_or_else(|_| Json::Object(BTreeMap::new()));
            if let Json::Object(values) = &mut body {
                values.insert("suite".to_string(), Json::string("pace"));
            }
            admin_benchmarks::handle(
                state,
                &HttpRequest {
                    method: "POST".to_string(),
                    path: "/admin/benchmarks/runs".to_string(),
                    headers: request.headers.clone(),
                    body: body.encode().into_bytes(),
                },
                "/admin/benchmarks/runs",
            )
            .unwrap_or_else(|| HttpResponse::error(500, "benchmark dispatcher unavailable"))
        }
        _ => HttpResponse::error(404, "admin route not found"),
    }
}
