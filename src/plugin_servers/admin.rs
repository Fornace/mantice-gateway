use super::*;
use store::Installed;

type Reply = Result<HttpResponse, HttpResponse>;

fn bad(error: impl Into<String>) -> HttpResponse {
    HttpResponse::error(400, error)
}
fn internal(error: String) -> HttpResponse {
    HttpResponse::error(500, error)
}
fn missing() -> HttpResponse {
    HttpResponse::error(404, "plugin or repository not found")
}
fn conflict(error: impl Into<String>) -> HttpResponse {
    HttpResponse::error(409, error)
}
fn body(request: &HttpRequest) -> Result<Json, HttpResponse> {
    Json::parse(&request.body).map_err(bad)
}
fn ok() -> Reply {
    Ok(HttpResponse::json(200, object([("ok", Json::Bool(true))])))
}

pub(super) fn handle(
    runtime: &ExternalPluginRuntime,
    state: &AppState,
    request: &HttpRequest,
    path: &str,
) -> Option<HttpResponse> {
    let path = path.strip_prefix("/admin/plugins")?;
    if !path.is_empty() && !path.starts_with('/') {
        return None;
    }
    Some(route(runtime, state, request, path).unwrap_or_else(|error| error))
}

fn route(
    runtime: &ExternalPluginRuntime,
    state: &AppState,
    request: &HttpRequest,
    path: &str,
) -> Reply {
    let parts: Vec<_> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
    let method = request.method.as_str();
    if let [id, "proxy", rest @ ..] = parts.as_slice() {
        repo::id(id).map_err(bad)?;
        let _guard = runtime.lifecycle.lock().expect("plugin lifecycle lock");
        if !state.generation.control_writes_enabled() {
            return Err(HttpResponse::error(503, "plugin changes are paused"));
        }
        return Ok(proxy::admin(runtime, state, request, id, &rest.join("/")));
    }
    if let [id, "auth", "start" | "status" | "callback"] | [id, "quotas"] = parts.as_slice() {
        repo::id(id).map_err(bad)?;
        let operation = parts[1..].join("/");
        if !matches!(
            (method, operation.as_str()),
            ("GET", "auth/status" | "quotas") | ("POST", "auth/start" | "auth/callback")
        ) {
            return Err(HttpResponse::error(405, "unsupported plugin admin method"));
        }
        return Ok(if operation == "quotas" {
            proxy::quotas(runtime, state, request, id, &operation)
        } else {
            auth::handle(runtime, state, request, id, &operation)
        });
    }
    if method == "GET" && path.is_empty() {
        return list(runtime, state);
    }
    if method == "POST" && parts == ["repos", "preview"] {
        let value = body(request)?;
        let repo = repo::fetch(text(&value, "url"), state.upstream_http_limits).map_err(bad)?;
        return Ok(HttpResponse::json(200, repo.json()));
    }
    let _guard = runtime.lifecycle.lock().expect("plugin lifecycle lock");
    if !state.generation.control_writes_enabled() || state.shutting_down.load(Ordering::Relaxed) {
        return Err(HttpResponse::error(503, "plugin changes are paused"));
    }
    let db = &state.db;
    match (method, parts.as_slice()) {
        ("POST", ["repos"]) => {
            let value = body(request)?;
            let repo = repo::fetch(text(&value, "url"), state.upstream_http_limits).map_err(bad)?;
            store::save_repo(db, &repo).map_err(conflict)?;
            Ok(HttpResponse::json(201, repo.json()))
        }
        ("POST", ["repos", id, "refresh"]) => {
            repo::id(id).map_err(bad)?;
            let previous = store::repositories(db)
                .map_err(internal)?
                .into_iter()
                .find(|repo| text(&repo.manifest, "id") == *id)
                .ok_or_else(missing)?;
            let repo = repo::fetch(&previous.url, state.upstream_http_limits).map_err(bad)?;
            if text(&repo.manifest, "id") != *id {
                return Err(conflict("repository ID changed"));
            }
            store::save_repo(db, &repo).map_err(internal)?;
            Ok(HttpResponse::json(200, repo.json()))
        }
        ("DELETE", ["repos", id]) => {
            repo::id(id).map_err(bad)?;
            store::delete_repo(db, id).map_err(internal)?;
            ok()
        }
        ("POST", ["install"]) => install(runtime, state, &body(request)?),
        ("POST", [id, "toggle" | "restart"]) | ("DELETE", [id]) => {
            repo::id(id).map_err(bad)?;
            let mut rows = store::installed(db).map_err(internal)?;
            let index = rows
                .iter()
                .position(|row| row.id == *id)
                .ok_or_else(missing)?;
            if method == "DELETE" {
                let _routing = state.routing_update.lock().expect("routing update lock");
                let mut registry = state.routing.read().expect("routing lock").clone();
                let quarantined = accounts::quarantine(&mut registry, &rows[index]);
                store::uninstall(db, id, &quarantined).map_err(internal)?;
                runtime.forget(id);
                let removed = rows.remove(index);
                runtime.publish(&rows);
                apply_routing_snapshot(state, registry);
                let cleanup_error = if removed.mode == "binary" {
                    supervisor::remove(db, id).err().unwrap_or_default()
                } else {
                    String::new()
                };
                if !cleanup_error.is_empty() {
                    eprintln!("plugin {id} uninstall cleanup: {cleanup_error}");
                }
                return Ok(HttpResponse::json(
                    200,
                    object([
                        ("ok", Json::Bool(true)),
                        ("lastError", Json::string(cleanup_error)),
                    ]),
                ));
            }
            let mut row = rows[index].clone();
            if parts[1] == "toggle" {
                row.enabled = body(request)?
                    .get("enabled")
                    .and_then(Json::as_bool)
                    .ok_or_else(|| bad("enabled must be a boolean"))?;
            } else if !row.enabled {
                return Err(conflict("enable the plugin before restarting"));
            }
            row.status = "stopped".into();
            row.last_error.clear();
            row.updated_at = unix_seconds();
            store::save_plugin(db, &row).map_err(internal)?;
            runtime.forget(id);
            rows[index] = row;
            runtime.reconcile(state, &rows, false);
            runtime.status(&mut rows[index]);
            Ok(HttpResponse::json(200, rows[index].json()))
        }
        _ => Err(missing()),
    }
}

fn list(runtime: &ExternalPluginRuntime, state: &AppState) -> Reply {
    let repos = store::repositories(&state.db).map_err(internal)?;
    let mut rows = store::installed(&state.db).map_err(internal)?;
    // Use the last observed readiness; listing does not call plugin servers.
    let mut kinds = Vec::new();
    for row in &mut rows {
        runtime.status(row);
        if !row.enabled {
            continue;
        }
        for kind in items(&row.manifest, "providerTypes") {
            if let Some(mut kind) = kind.as_object().cloned() {
                kind.insert("pluginId".into(), Json::string(&row.id));
                kinds.push(Json::Object(kind));
            }
        }
    }
    Ok(HttpResponse::json(
        200,
        object([
            ("platform", Json::string(supervisor::platform())),
            (
                "repositories",
                Json::Array(repos.iter().map(repo::Repository::json).collect()),
            ),
            (
                "plugins",
                Json::Array(rows.iter().map(Installed::json).collect()),
            ),
            ("providerTypes", Json::Array(kinds)),
        ]),
    ))
}

fn install(runtime: &ExternalPluginRuntime, state: &AppState, input: &Json) -> Reply {
    let db = &state.db;
    let mut rows = store::installed(db).map_err(internal)?;
    let now = unix_seconds();
    let mut row = Installed {
        enabled: true,
        installed_at: now,
        updated_at: now,
        auth_token: text(input, "authToken").into(),
        ..Installed::default()
    };
    let mut asset = None;
    if input.get("repoId").is_some() {
        let repo_id = repo::id(text(input, "repoId")).map_err(bad)?;
        row.id = repo::id(text(input, "pluginId")).map_err(bad)?.into();
        let repo = store::repositories(db)
            .map_err(internal)?
            .into_iter()
            .find(|repo| text(&repo.manifest, "id") == repo_id)
            .ok_or_else(missing)?;
        row.repo_url = repo.url;
        let manifest = items(&repo.manifest, "plugins")
            .iter()
            .find(|item| text(item, "id") == row.id)
            .ok_or_else(missing)?;
        let spec = manifest.get("runtime").expect("valid runtime");
        asset = supervisor::binary(manifest).cloned();
        row.oci_image = spec
            .get("oci")
            .map(|oci| text(oci, "image"))
            .unwrap_or_default()
            .into();
        row.mode = input
            .get("mode")
            .and_then(Json::as_str)
            .unwrap_or_else(|| {
                if input.get("endpointUrl").is_some() {
                    "remote"
                } else if asset.is_some() {
                    "binary"
                } else if !text(spec, "remoteUrl").is_empty() {
                    "remote"
                } else {
                    "oci"
                }
            })
            .into();
        row.endpoint_url = input
            .get("endpointUrl")
            .and_then(Json::as_str)
            .unwrap_or_else(|| {
                if row.mode == "remote" {
                    text(spec, "remoteUrl")
                } else {
                    ""
                }
            })
            .into();
    } else {
        if input.get("id").is_some() {
            row.id = repo::id(text(input, "id")).map_err(bad)?.into();
        }
        row.mode = "remote".into();
        row.endpoint_url = text(input, "endpointUrl").into();
    }
    let exists = |id: &str| rows.iter().any(|row| row.id == id);
    if exists(&row.id) {
        return Err(conflict("plugin is already installed"));
    }
    let result = (|| {
        match row.mode.as_str() {
            "binary" => supervisor::download(
                db,
                &mut row,
                asset
                    .as_ref()
                    .ok_or_else(|| bad("no binary for this platform"))?,
                state.upstream_http_limits,
            )
            .map_err(bad)?,
            "remote" | "oci" => {
                if row.mode == "oci" && row.oci_image.is_empty() {
                    return Err(bad("repository does not declare an OCI image"));
                }
                row.endpoint_url = repo::endpoint(&row.endpoint_url).map_err(bad)?.into();
            }
            _ => return Err(bad("mode must be binary, remote, or oci")),
        }
        let (endpoint, manifest, child) = supervisor::start(db, &row, state.upstream_http_limits)
            .map_err(|error| HttpResponse::error(502, error))?;
        if row.id.is_empty() {
            row.id = text(&manifest, "id").into();
        }
        if exists(&row.id) {
            return Err(conflict("plugin is already installed"));
        }
        runtime
            .check_kinds(&rows, &row.id, &manifest)
            .map_err(conflict)?;
        row.manifest = manifest;
        row.status = "healthy".into();
        store::save_plugin(db, &row).map_err(internal)?;
        runtime.ready(&row, endpoint, child);
        runtime.record_install(&row);
        Ok(HttpResponse::json(201, row.json()))
    })();
    if result.is_err()
        && row.mode == "binary"
        && !row.binary_path.is_empty()
        && let Err(error) = supervisor::remove(db, &row.id)
    {
        eprintln!("plugin install cleanup: {error}");
    }
    if result.is_ok() {
        rows.push(row);
        runtime.publish(&rows);
    }
    result
}
