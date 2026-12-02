use crate::*;

pub(crate) fn handle_request(state: &Arc<AppState>, request: HttpRequest) -> HttpResponse {
    let path_owned = request
        .path
        .split('?')
        .next()
        .unwrap_or(&request.path)
        .to_string();
    let path = path_owned.as_str();
    if request.method == "GET" && path == "/warmz" {
        let (slot, serving, _, _) = state.generation.snapshot();
        return HttpResponse::json(
            200,
            object([
                ("status", Json::string("warm")),
                ("slot", Json::string(slot)),
                ("serving", Json::Bool(serving)),
            ]),
        );
    }
    if request.method == "GET"
        && matches!(
            path,
            "/healthz" | "/readyz" | "/livez" | "/health/readiness" | "/health/liveliness"
        )
    {
        let draining = state.shutting_down.load(Ordering::Relaxed) || !state.generation.serving();
        let readiness = matches!(path, "/healthz" | "/readyz" | "/health/readiness");
        return HttpResponse::json(
            if draining && readiness { 503 } else { 200 },
            object([
                (
                    "status",
                    Json::string(if draining { "draining" } else { "ok" }),
                ),
                (
                    "providers",
                    Json::number(state.providers.read().expect("providers lock").len()),
                ),
                (
                    "deployments",
                    Json::number(state.deployments.read().expect("deployments lock").len()),
                ),
                (
                    "uptime_seconds",
                    Json::number(unix_seconds() - state.stats.started_at),
                ),
            ]),
        );
    }
    if let Some(response) = plugin::active_plugin().handle_public_route(state, &request, path) {
        return response;
    }
    if path == "/setup" {
        if !setup_required(state) {
            return login_redirect("/routes");
        }
        if request.method == "GET" {
            return handle_setup_page(state, &request, None, 200);
        }
        if request.method == "POST" {
            return handle_page_setup(state, &request);
        }
    }
    if path == "/login" {
        if setup_required(state) {
            return setup_redirect(request_query(&request).get("next").map(String::as_str));
        }
        if request.method == "GET" {
            return handle_login_page(state, &request, None, 200);
        }
        if request.method == "POST" {
            return handle_page_login(state, &request);
        }
    }
    if request.method == "GET"
        && let Some(asset) = ui_assets::get(path).or_else(|| {
            path.starts_with("/ui/plugins/")
                .then(|| plugin::active_plugin().extra_ui_asset(path))
                .flatten()
        })
    {
        let mut response = HttpResponse::text(200, asset.content_type, asset.body.to_vec());
        response
            .headers
            .push(("Cache-Control".to_string(), "no-cache".to_string()));
        return response;
    }
    if request.method == "GET" && is_spa_path(path) {
        if setup_required(state) && is_browser_navigation(&request) {
            return setup_redirect(Some(&request.path));
        }
        if !is_admin(state, &request) && is_browser_navigation(&request) {
            return login_redirect(&request.path);
        }
        let page = if matches!(path, "/" | "/routes" | "/groups" | "/routing") {
            plugin::UiPage::Routing
        } else {
            plugin::UiPage::Console
        };
        let tags = plugin::active_plugin().extra_head_tags(page);
        let mut body = ui_assets::APP_SHELL
            .replace("<!-- plugin-head -->", &tags)
            .into_bytes();
        if !is_admin(state, &request) {
            body.extend_from_slice(b"\n<!-- /session/login /session/status /session/logout autocomplete=\"username\" autocomplete=\"current-password\" -->");
        }
        let mut response = HttpResponse::text(200, "text/html; charset=utf-8", body);
        response.headers.push((
            "Content-Security-Policy".to_string(),
            "default-src 'self'; script-src 'self'; script-src-attr 'none'; style-src 'self'; style-src-attr 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'".to_string(),
        ));
        response
            .headers
            .push(("Cache-Control".to_string(), "no-cache".to_string()));
        return response;
    }
    if path == "/api/favilla/claim" {
        return match request.method.as_str() {
            "GET" => favilla_connect::handle_claim_preview(state, &request),
            "POST" => favilla_connect::handle_claim_redeem(state, &request),
            _ => HttpResponse::error(405, "method not allowed"),
        };
    }
    if request.method == "POST"
        && path == "/admin/favilla/connect-link"
        && favilla_connect::is_control_token_authorized(&request)
    {
        return favilla_connect::handle_create_link(state, &request);
    }
    if request.method == "POST" && matches!(path, "/session/login" | "/auth/login") {
        return handle_login(state, &request);
    }
    if request.method == "GET" && matches!(path, "/session/status" | "/auth/session") {
        return handle_session(state, &request);
    }
    if request.method == "POST" && matches!(path, "/session/logout" | "/auth/logout") {
        return handle_logout(state, &request);
    }
    if request.method == "GET" && path == "/metrics" {
        return metrics_response(state);
    }
    if path.starts_with("/admin/") {
        if !is_admin(state, &request) {
            return HttpResponse::error(401, "authentication required");
        }
        return handle_admin(state, request, path);
    }
    if request.method == "GET" && path.starts_with("/v1/videos/generations/") {
        let principal = match authenticate_api_principal(state, &request) {
            Ok(principal) => principal,
            Err(response) => return response,
        };
        let id = path.trim_start_matches("/v1/videos/generations/");
        if id.is_empty() || id.contains('/') {
            return unknown_route_error();
        }
        return video_tasks::poll(state, id, &principal);
    }
    if request.method == "GET" && path.starts_with("/v1/media/tasks/") {
        let principal = match authenticate_api_principal(state, &request) {
            Ok(principal) => principal,
            Err(response) => return response,
        };
        let id = path.trim_start_matches("/v1/media/tasks/");
        if id.is_empty() || id.contains('/') {
            return unknown_route_error();
        }
        return media_tasks::poll(state, id, &principal);
    }
    if batches::is_resource(path) {
        let principal = match authenticate_api_principal(state, &request) {
            Ok(principal) => principal,
            Err(response) => return response,
        };
        return batches::handle(state, request, principal);
    }
    let canonical_path = canonical_api_path(path);
    if response_jobs::is_resource(path) {
        let principal = match response_jobs::authenticate(state, &request) {
            Ok(principal) => principal,
            Err(response) => return response,
        };
        return response_jobs::handle_resource(state, &request, &principal, &mut None);
    }
    let supported = matches!(
        (request.method.as_str(), canonical_path),
        ("GET", "/v1/models")
            | ("POST", "/v1/chat/completions")
            | ("POST", "/v1/completions")
            | ("POST", "/v1/responses")
            | ("POST", "/v1/messages")
            | ("POST", "/v1/embeddings")
            | ("POST", "/v1/systemone")
            | ("POST", "/v1/audio/speech")
            | ("POST", "/v1/audio/transcriptions")
            | ("POST", "/v1/images/edits")
            | ("POST", "/v1/images/generations")
            | ("POST", "/v1/videos/generations")
            | ("POST", "/v1/media/tasks")
    );
    if !supported {
        return unknown_route_error();
    }
    let principal = match authenticate_api_principal(state, &request) {
        Ok(token) => token,
        Err(response) => return metering::rejected_before_dispatch(state, &request, response),
    };
    if canonical_path == "/v1/models" {
        return list_models(state);
    }
    inference_entry::handle(state, request, canonical_path, principal)
}

pub(crate) fn canonical_api_path(path: &str) -> &str {
    match path {
        "/models" => "/v1/models",
        "/chat/completions" => "/v1/chat/completions",
        "/completions" => "/v1/completions",
        "/responses" => "/v1/responses",
        "/embeddings" => "/v1/embeddings",
        "/audio/speech" => "/v1/audio/speech",
        "/audio/transcriptions" => "/v1/audio/transcriptions",
        "/images/edits" => "/v1/images/edits",
        "/images/generations" => "/v1/images/generations",
        "/videos/generations" => "/v1/videos/generations",
        "/media/tasks" => "/v1/media/tasks",
        "/systemone" => "/v1/systemone",
        _ => path,
    }
}
