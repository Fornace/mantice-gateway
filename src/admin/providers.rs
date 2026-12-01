//! Provider account lifecycle.
//!
//! `admin_delete_provider` cascade-removes an account and the routing objects that
//! cannot survive without it: its deployments, the model groups left without any
//! destination, and the aliases/fallbacks that pointed at those groups. Validation
//! runs inside `replace_routing` as the safety net.
//!
//! `admin_probe_provider` resolves a TRANSIENT provider config that is never
//! persisted and asks the upstream /models endpoint whether the credentials work,
//! so the console can verify a key before committing it to the registry.

use crate::*;

pub(crate) fn admin_list_providers(state: &AppState) -> HttpResponse {
    let registry = state.routing.read().expect("routing lock").clone();
    let data = state
        .providers
        .read()
        .expect("providers lock")
        .iter()
        .map(|provider| {
            let config = provider.config.read().expect("provider config lock");
            let health = provider.health.lock().expect("provider health lock");
            let mut fields = vec![
                ("id", Json::string(&config.id)),
                ("name", Json::string(&config.name)),
                ("kind", Json::string(&config.kind)),
                ("protocol", Json::string(&config.protocol)),
                ("base_url", Json::string(&config.base_url)),
                ("auth_kind", Json::string(&config.auth_kind)),
                (
                    "credential",
                    plugin::active_plugin()
                        .redact_credential(&config)
                        .unwrap_or_else(|| {
                            if plugin_servers::external_account(&config) {
                                Json::Null
                            } else {
                                masked_provider_credential(&config.credential)
                            }
                        }),
                ),
                (
                    "credential_editable",
                    Json::Bool(generic_credential_editable(&config)),
                ),
                ("adapter_count", Json::number(config.adapters.len() as u64)),
                (
                    "credential_configured",
                    Json::Bool(
                        plugin::active_plugin()
                            .resolve_credential(&registry, &config.id)
                            .map_or_else(
                                || provider_credentials_configured(&config),
                                |resolved| {
                                    resolved.is_ok_and(|config| {
                                        provider_credentials_configured(&config)
                                    })
                                },
                            ),
                    ),
                ),
                ("timeout_ms", Json::number(config.timeout_ms)),
                ("enabled", Json::Bool(config.enabled)),
                ("inflight", Json::number(health.inflight)),
                ("successes", Json::number(health.successes)),
                ("failures", Json::number(health.failures)),
                ("ewma_micros", Json::number(health.ewma_micros)),
                (
                    "circuit_open_until",
                    Json::number(health.circuit_open_until),
                ),
                ("last_discovery", Json::number(health.last_discovery)),
            ];
            if let Some(id) = &config.plugin_id {
                fields.push(("plugin_id", Json::string(id)));
            }
            if let Some(owner) = &config.owner {
                fields.push(("owner", Json::string(owner)));
            }
            // OAuth health from the refresh loop's own bookkeeping, when this
            // process has refreshed the account at least once.
            if config.auth_kind == crate::oauth_refresh::OAUTH_REFRESH_AUTH_KIND
                && let Some(oauth) = crate::oauth_refresh::refresh_health(&config.id)
            {
                fields.push((
                    "oauth",
                    object([
                        ("last_refresh_at", Json::number(oauth.last_refresh_at)),
                        ("last_refresh_ok", Json::Bool(oauth.last_refresh_ok)),
                        ("refresh_failures", Json::number(oauth.refresh_failures)),
                    ]),
                ));
            }
            object(fields)
        })
        .collect();
    HttpResponse::json(200, object([("data", Json::Array(data))]))
}

fn parsed_provider(body: &[u8]) -> Result<(Json, ProviderConfig), HttpResponse> {
    let value = Json::parse(body).map_err(|error| HttpResponse::error(400, error))?;
    let provider = provider_from_json(&value).map_err(|error| HttpResponse::error(400, error))?;
    Ok((value, provider))
}

pub fn persist_registry(state: &AppState, registry: &RoutingRegistry) -> Result<(), HttpResponse> {
    state
        .db
        .replace_routing(registry)
        .and_then(|_| reload_routing(state))
        .map_err(|error| HttpResponse::error(500, error))
}

pub(crate) fn admin_create_provider(state: &AppState, body: &[u8]) -> HttpResponse {
    let (_value, provider) = match parsed_provider(body) {
        Ok(parsed) => parsed,
        Err(response) => return response,
    };
    let _update = state.routing_update.lock().expect("routing update lock");
    let mut registry = state.routing.read().expect("routing lock").clone();
    if registry
        .providers
        .iter()
        .any(|existing| existing.id == provider.id)
    {
        return HttpResponse::error(
            409,
            format!(
                "provider {} already exists; update its identity-bound URL",
                provider.id
            ),
        );
    }
    registry.providers.push(provider.clone());
    if let Err(response) = persist_registry(state, &registry) {
        return response;
    }
    HttpResponse::json(201, object([("id", Json::string(provider.id))]))
}

pub(crate) fn admin_update_provider(
    state: &AppState,
    provider_id: &str,
    body: &[u8],
) -> HttpResponse {
    // Account switches only change the enabled bit under the registry lock.
    // They must not round-trip stale provider settings or managed credentials.
    if let Ok(value @ Json::Object(_)) = Json::parse(body)
        && value.get("enabled").is_some()
        && let Json::Object(fields) = &value
        && fields.len() == 1
    {
        let Some(Json::Bool(enabled)) = value.get("enabled") else {
            return HttpResponse::error(400, "enabled must be a boolean");
        };
        let _update = state.routing_update.lock().expect("routing update lock");
        let mut registry = state.routing.read().expect("routing lock").clone();
        let Some(provider) = registry.providers.iter_mut().find(|p| p.id == provider_id) else {
            return HttpResponse::error(404, format!("provider {provider_id} not found"));
        };
        provider.enabled = *enabled;
        if let Err(response) = persist_registry(state, &registry) {
            return response;
        }
        return HttpResponse::json(
            200,
            object([
                ("id", Json::string(provider_id)),
                ("enabled", Json::Bool(*enabled)),
            ]),
        );
    }
    let (value, mut provider) = match parsed_provider(body) {
        Ok(parsed) => parsed,
        Err(response) => return response,
    };
    if provider.id != provider_id {
        return HttpResponse::error(409, "provider ID is immutable");
    }
    let _update = state.routing_update.lock().expect("routing update lock");
    let mut registry = state.routing.read().expect("routing lock").clone();
    let Some(index) = registry
        .providers
        .iter()
        .position(|existing| existing.id == provider_id)
    else {
        return HttpResponse::error(404, format!("provider {provider_id} not found"));
    };
    let existing = &registry.providers[index];
    if let Err(error) = plugin_servers::check_account_identity(existing, &provider) {
        return HttpResponse::error(409, error);
    }
    if value.get("adapters").is_none() {
        provider.adapters = existing.adapters.clone();
    }
    // Owner labels are managed by the federated join, not the generic form.
    if value.get("owner").is_none() {
        provider.owner = existing.owner.clone();
    }
    if value.get("credential").is_none() {
        provider.credential = existing.credential.clone();
    } else if !generic_credential_editable(existing) {
        return HttpResponse::error(
            409,
            "this credential is managed by its specialized authentication flow",
        );
    } else {
        merge_kept_credentials(&mut provider.credential, &existing.credential);
    }
    if provider.auth_kind != existing.auth_kind
        && (!generic_credential_editable(existing)
            || !generic_credential_editable(&provider)
            || value.get("credential").is_none())
    {
        return HttpResponse::error(
            409,
            "changing this authentication kind requires a complete supported credential",
        );
    }
    registry.providers[index] = provider.clone();
    if let Err(response) = persist_registry(state, &registry) {
        return response;
    }
    HttpResponse::json(200, object([("id", Json::string(provider.id))]))
}

pub(crate) fn admin_delete_provider(state: &AppState, provider_id: &str) -> HttpResponse {
    let _update = state.routing_update.lock().expect("routing update lock");
    let mut registry = state.routing.read().expect("routing lock").clone();
    let before = registry.providers.len();
    registry
        .providers
        .retain(|provider| provider.id != provider_id);
    if registry.providers.len() == before {
        return HttpResponse::error(404, format!("provider {provider_id} not found"));
    }
    registry
        .deployments
        .retain(|deployment| deployment.provider_id != provider_id);
    let has_destination = |name: &str| {
        let wildcard = format!("{name}/*");
        registry
            .deployments
            .iter()
            .any(|deployment| deployment.model_group == name || deployment.model_group == wildcard)
    };
    let removed_groups: Vec<String> = registry
        .model_groups
        .iter()
        .filter(|group| !has_destination(&group.name))
        .map(|group| group.name.clone())
        .collect();
    registry
        .model_groups
        .retain(|group| has_destination(&group.name));
    let orphaned = |name: &str| removed_groups.iter().any(|group| group == name);
    registry.aliases.retain(|_, target| !orphaned(target));
    registry.fallbacks.retain(|source, _| !orphaned(source));
    for targets in registry.fallbacks.values_mut() {
        targets.retain(|target| !orphaned(target));
    }
    registry.fallbacks.retain(|_, targets| !targets.is_empty());
    let enabled_providers: std::collections::HashSet<&str> = registry
        .providers
        .iter()
        .filter(|provider| provider.enabled)
        .map(|provider| provider.id.as_str())
        .collect();
    for group in registry
        .model_groups
        .iter_mut()
        .filter(|group| group.enabled)
    {
        let served = registry.deployments.iter().any(|deployment| {
            deployment.enabled
                && deployment.model_group == group.name
                && enabled_providers.contains(deployment.provider_id.as_str())
        });
        if !served {
            group.enabled = false;
        }
    }
    if registry.providers.is_empty()
        || registry.deployments.is_empty()
        || registry.model_groups.is_empty()
    {
        return HttpResponse::error(
            409,
            "cannot delete the last routing target; the gateway keeps at least one provider, deployment, and group",
        );
    }
    if let Err(response) = persist_registry(state, &registry) {
        return response;
    }
    if let Err(error) = plugin::active_plugin().on_provider_deleted(state, provider_id) {
        eprintln!("provider {provider_id} plugin cleanup failed: {error}");
    }
    if let Err(error) = state.db.replace_discovery(provider_id, &[]) {
        eprintln!("provider {provider_id} discovery cleanup failed after deletion: {error}");
    } else {
        publish_provider_models(provider_id, &[]);
    }
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("id", Json::string(provider_id)),
            (
                "removed_groups",
                Json::Array(removed_groups.into_iter().map(Json::string).collect()),
            ),
        ]),
    )
}

fn probe_config(
    state: &AppState,
    body: &[u8],
    existing_id: Option<&str>,
) -> Result<ProviderConfig, HttpResponse> {
    let (value, mut config) = parsed_provider(body)?;
    // Administrative probes stay finite: a zero (unlimited) generation
    // timeout still probes with an explicit 30s ceiling.
    config.timeout_ms = timeout_policy::bounded_ms(config.timeout_ms, 30_000);
    config.enabled = true;
    config.adapters.clear();
    if let Some(provider_id) = existing_id {
        if config.id != provider_id {
            return Err(HttpResponse::error(409, "provider ID is immutable"));
        }
        let registry = state.routing.read().expect("routing lock");
        let Some(existing) = registry
            .providers
            .iter()
            .find(|provider| provider.id == provider_id)
        else {
            return Err(HttpResponse::error(
                404,
                format!("provider {provider_id} not found"),
            ));
        };
        plugin_servers::check_account_identity(existing, &config)
            .map_err(|error| HttpResponse::error(409, error))?;
        if value.get("credential").is_none() {
            config.credential = existing.credential.clone();
        } else if !generic_credential_editable(existing) {
            return Err(HttpResponse::error(
                409,
                "this credential is managed by its specialized authentication flow",
            ));
        } else {
            merge_kept_credentials(&mut config.credential, &existing.credential);
        }
    }
    Ok(config)
}

pub(crate) fn admin_probe_provider(state: &AppState, body: &[u8]) -> HttpResponse {
    probe_provider(state, body, None)
}

pub(crate) fn admin_probe_provider_update(
    state: &AppState,
    provider_id: &str,
    body: &[u8],
) -> HttpResponse {
    probe_provider(state, body, Some(provider_id))
}

fn probe_provider(state: &AppState, body: &[u8], provider_id: Option<&str>) -> HttpResponse {
    let config = match probe_config(state, body, provider_id) {
        Ok(config) => config,
        Err(response) => return response,
    };
    match discover_provider_models(&config, state.upstream_http_limits) {
        Ok(models) => {
            let count = models.len();
            let sample = models
                .into_iter()
                .take(8)
                .map(|model| Json::string(model.id))
                .collect();
            HttpResponse::json(
                200,
                object([
                    ("ok", Json::Bool(true)),
                    ("count", Json::number(count)),
                    ("sample", Json::Array(sample)),
                ]),
            )
        }
        Err(error) => HttpResponse::json(
            200,
            object([("ok", Json::Bool(false)), ("error", Json::string(&error))]),
        ),
    }
}
