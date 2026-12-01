use super::*;

pub(super) fn safe_path(path: &str) -> bool {
    archive::relative(path)
}

pub(super) fn asset(
    runtime: &ExternalPluginRuntime,
    request: &HttpRequest,
    path: &str,
) -> Option<HttpResponse> {
    let path = path.strip_prefix("/ui/ext/")?;
    let handle = || -> Result<HttpResponse, HttpResponse> {
        if request.method != "GET" {
            return Err(HttpResponse::error(405, "expected GET"));
        }
        let (id, asset) = path
            .split_once('/')
            .filter(|(id, asset)| repo::valid_id(id) && safe_path(asset))
            .ok_or_else(|| HttpResponse::error(404, "plugin asset not found"))?;
        let mime = match asset.rsplit_once('.').map(|(_, ext)| ext) {
            Some("js" | "mjs") => "application/javascript",
            Some("css") => "text/css",
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("webp") => "image/webp",
            Some("gif") => "image/gif",
            Some("svg") => "image/svg+xml",
            Some("ico") => "image/x-icon",
            Some("woff2") => "font/woff2",
            _ => return Err(HttpResponse::error(404, "unsupported plugin asset type")),
        };
        let endpoint = runtime
            .endpoint(id)
            .ok_or_else(|| HttpResponse::error(404, "plugin is not running"))?;
        let response = endpoint
            .request(
                "GET",
                &format!("/v1/ui/{asset}"),
                &[],
                "",
                UpstreamHttpLimits::default(),
                5_000,
            )
            .map_err(|error| HttpResponse::error(502, error))?;
        if !client::good(response.status) {
            return Err(HttpResponse::error(404, "plugin asset not found"));
        }
        let mut response = HttpResponse::text(200, mime, response.body);
        response.headers = vec![
            (
                "Content-Security-Policy".into(),
                "sandbox; default-src 'none'; style-src 'unsafe-inline'".into(),
            ),
            ("Cache-Control".into(), "no-store".into()),
        ];
        Ok(response)
    };
    Some(handle().unwrap_or_else(|error| error))
}

pub(super) fn admin(
    runtime: &ExternalPluginRuntime,
    state: &AppState,
    request: &HttpRequest,
    id: &str,
    subpath: &str,
) -> HttpResponse {
    if !safe_path(subpath) {
        return HttpResponse::error(400, "invalid proxy path");
    }
    let Some(endpoint) = runtime.endpoint(id) else {
        return HttpResponse::error(409, "plugin is not running");
    };
    let query = request.path.split_once('?').map_or("", |(_, query)| query);
    if query
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'#')
    {
        return HttpResponse::error(400, "invalid proxy query");
    }
    let mut path = format!("/v1/admin/{subpath}");
    if !query.is_empty() {
        path.push('?');
        path.push_str(query);
    }
    let content_type = request
        .headers
        .get("content-type")
        .map(String::as_str)
        .unwrap_or_default();
    let reply = endpoint.request(
        &request.method,
        &path,
        &request.body,
        content_type,
        state.upstream_http_limits,
        10_000,
    );
    match reply {
        Ok(reply) if reply.status >= 200 && !(300..400).contains(&reply.status) => {
            let mime = match reply.content_type.split(';').next().unwrap_or_default() {
                "application/json" => "application/json",
                "text/plain" => "text/plain; charset=utf-8",
                _ => "application/octet-stream",
            };
            let mut response = HttpResponse::text(reply.status, mime, reply.body);
            response
                .headers
                .push(("Cache-Control".into(), "no-store".into()));
            response
        }
        Ok(_) => HttpResponse::error(502, "plugin admin redirects are not forwarded"),
        Err(error) => HttpResponse::error(502, error),
    }
}

pub(super) fn auth(
    runtime: &ExternalPluginRuntime,
    state: &AppState,
    request: &HttpRequest,
    id: &str,
    path: &str,
) -> HttpResponse {
    let Some(endpoint) = runtime.endpoint(id) else {
        return HttpResponse::error(409, "plugin is not running");
    };
    let mut upstream = format!("/v1/{path}");
    if let Some((_, query)) = request.path.split_once('?') {
        if query
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'#')
        {
            return HttpResponse::error(400, "invalid auth query");
        }
        upstream.push('?');
        upstream.push_str(query);
    }
    let (status, mut value) = match endpoint.json(
        &request.method,
        &upstream,
        &request.body,
        state.upstream_http_limits,
        10_000,
    ) {
        Ok(reply) => reply,
        Err(error) => return HttpResponse::error(502, error),
    };
    if let Json::Object(fields) = &mut value
        && let Some(credentials) = fields.remove("credentials")
        && client::good(status)
        && text(&value, "status") == "connected"
    {
        if path == "auth/start" || credentials.as_object().is_none() {
            return HttpResponse::error(502, "invalid plugin auth completion");
        }
        let _guard = state.routing_update.lock().expect("routing update lock");
        if !state.generation.control_writes_enabled() {
            return HttpResponse::error(503, "control-plane writes frozen for deploy handoff");
        }
        let mut registry = state.routing.read().expect("routing lock").clone();
        let provider_id = text(&value, "providerId");
        let provider = registry
            .providers
            .iter_mut()
            .find(|provider| provider.id == provider_id);
        let Some(provider) = provider.filter(|provider| {
            runtime.owns(provider).is_some_and(|owner| {
                owner.id == id
                    && owner
                        .endpoint
                        .is_some_and(|current| Arc::ptr_eq(&current, &endpoint))
            })
        }) else {
            return HttpResponse::error(
                409,
                "auth result does not match an active plugin provider",
            );
        };
        provider.credential = credentials;
        if let Err(response) = persist_registry(state, &registry) {
            return response;
        }
    }
    if !(200..300).contains(&status) && !(400..600).contains(&status) {
        return HttpResponse::error(502, "invalid plugin admin response status");
    }
    let mut response = HttpResponse::json(status, value);
    response
        .headers
        .push(("Cache-Control".into(), "no-store".into()));
    response
}
