//! Discovery admin surface: catalogue snapshot endpoints and the background
//! refresh loop. Upstream catalogue fetching lives in discovery_catalogue.

use crate::*;

pub(crate) fn admin_discover(state: &AppState) -> HttpResponse {
    let providers = discover_all(state);
    let failure_count = providers
        .iter()
        .filter(|result| result.get("ok").and_then(Json::as_bool) == Some(false))
        .count();
    HttpResponse::json(
        if failure_count == 0 { 200 } else { 207 },
        object([
            ("ok", Json::Bool(failure_count == 0)),
            ("failure_count", Json::number(failure_count)),
            ("providers", Json::Array(providers)),
        ]),
    )
}

pub(crate) fn admin_discover_provider(state: &AppState, provider_id: &str) -> HttpResponse {
    let provider = state
        .providers
        .read()
        .expect("providers lock")
        .iter()
        .find(|provider| provider.config.read().expect("provider config lock").id == provider_id)
        .cloned();
    let Some(provider) = provider else {
        return HttpResponse::error(404, format!("provider {provider_id} not found"));
    };
    let config = provider
        .config
        .read()
        .expect("provider config lock")
        .clone();
    match discover_provider_models(&config, state.upstream_http_limits) {
        Ok(models) => {
            let _update = state.routing_update.lock().expect("routing update lock");
            if let Err(error) = state.db.replace_discovery(provider_id, &models) {
                return HttpResponse::error(500, error);
            }
            publish_provider_models(provider_id, &models);
            provider.health.lock().expect("health lock").last_discovery = unix_seconds();
            HttpResponse::json(
                200,
                object([
                    ("provider_id", Json::string(provider_id)),
                    (
                        "models",
                        Json::Array(
                            models
                                .into_iter()
                                .map(|model| Json::String(model.id))
                                .collect(),
                        ),
                    ),
                ]),
            )
        }
        Err(error) => HttpResponse::error(502, error),
    }
}

pub(crate) fn admin_discovery_inventory(state: &AppState) -> HttpResponse {
    match state.db.load_discovery(None) {
        Ok(rows) => HttpResponse::json(200, object([("data", Json::Array(rows))])),
        Err(error) => HttpResponse::error(500, error),
    }
}

pub(crate) fn spawn_discovery_loop(state: Arc<AppState>) {
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(state.discovery_ttl.max(30)));
            if state.shutting_down.load(Ordering::Relaxed) {
                break;
            }
            if state.generation.background_enabled() {
                for result in discover_all(&state) {
                    if result.get("ok").and_then(Json::as_bool) == Some(false) {
                        eprintln!("background provider discovery failed: {}", result.encode());
                    }
                }
            }
        }
    });
}

pub(crate) fn discover_all(state: &AppState) -> Vec<Json> {
    let providers = state.providers.read().expect("providers lock").clone();
    let mut results = Vec::new();
    for provider in providers {
        let config = provider
            .config
            .read()
            .expect("provider config lock")
            .clone();
        if !config.enabled {
            continue;
        }
        match discover_provider_models(&config, state.upstream_http_limits) {
            Ok(models) => {
                let _update = state.routing_update.lock().expect("routing update lock");
                match state.db.replace_discovery(&config.id, &models) {
                    Ok(()) => {
                        publish_provider_models(&config.id, &models);
                        provider.health.lock().expect("health lock").last_discovery =
                            unix_seconds();
                        results.push(object([
                            ("id", Json::string(config.id)),
                            (
                                "models",
                                Json::Array(
                                    models
                                        .into_iter()
                                        .map(|model| Json::String(model.id))
                                        .collect(),
                                ),
                            ),
                            ("ok", Json::Bool(true)),
                        ]));
                    }
                    Err(error) => results.push(object([
                        ("id", Json::string(config.id)),
                        ("ok", Json::Bool(false)),
                        (
                            "error",
                            Json::string(format!("discovery persistence failed: {error}")),
                        ),
                    ])),
                }
            }
            Err(error) => results.push(object([
                ("id", Json::string(config.id)),
                ("ok", Json::Bool(false)),
                ("error", Json::string(error)),
            ])),
        }
    }
    results
}
