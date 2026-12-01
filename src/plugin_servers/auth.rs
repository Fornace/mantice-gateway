use super::*;

const MAX_FLOWS: usize = 1024;

#[derive(Clone)]
pub(super) struct Flow {
    pub plugin_id: String,
    provider_id: String,
    revision: String,
    upstream_id: String,
    expires: Instant,
    endpoint: Arc<client::Endpoint>,
}

fn revision(provider: &ProviderConfig) -> Result<String, String> {
    let mut config = provider.clone();
    // Include credentials so a stale flow cannot overwrite a newer sign-in.
    config.base_url = resolved_provider_base_url(provider)?;
    Ok(sha256_hex(provider_to_json(&config).encode().as_bytes()))
}

impl Flow {
    pub fn matches_registry(&self, registry: &RoutingRegistry) -> bool {
        registry
            .providers
            .iter()
            .find(|p| p.id == self.provider_id)
            .is_some_and(|p| revision(p).is_ok_and(|hash| hash == self.revision))
    }
}

fn conflict() -> HttpResponse {
    HttpResponse::error(
        409,
        "plugin sign-in no longer matches the provider; start again",
    )
}

pub(super) fn handle(
    runtime: &ExternalPluginRuntime,
    state: &AppState,
    request: &HttpRequest,
    id: &str,
    path: &str,
) -> HttpResponse {
    run(runtime, state, request, id, path).unwrap_or_else(|error| error)
}

fn run(
    runtime: &ExternalPluginRuntime,
    state: &AppState,
    request: &HttpRequest,
    id: &str,
    path: &str,
) -> Result<HttpResponse, HttpResponse> {
    let _lifecycle = runtime.lifecycle.lock().expect("plugin lifecycle lock");
    let starting = path == "auth/start";
    let polling = path == "auth/status";
    let query = request_query(request);
    let mut input = if polling {
        Json::Null
    } else {
        Json::parse(&request.body).map_err(|_| HttpResponse::error(400, "invalid auth request"))?
    };
    let requested = |key| {
        if polling {
            query.get(key).map_or("", String::as_str)
        } else {
            text(&input, key)
        }
    };
    let provider_id = requested("providerId").to_owned();
    let flow_id = requested("flowId").to_owned();
    let snapshot = || -> Result<(ProviderConfig, Owner, String), HttpResponse> {
        if !state.generation.control_writes_enabled() {
            return Err(HttpResponse::error(503, "plugin changes are paused"));
        }
        let registry = state.routing.read().expect("routing lock");
        let p = registry
            .providers
            .iter()
            .find(|p| p.id == provider_id)
            .ok_or_else(conflict)?;
        let owner = runtime
            .owns(p)
            .filter(|owner| owner.id == id && text(&owner.kind, "authMode") == "interactive")
            .ok_or_else(conflict)?;
        Ok((
            p.clone(),
            owner,
            revision(p).map_err(|e| HttpResponse::error(400, e))?,
        ))
    };
    let (provider, endpoint, original_revision, flow) = {
        let _routing = state.routing_update.lock().expect("routing update lock");
        let (provider, owner, revision) = snapshot()?;
        let flow = if starting {
            None
        } else {
            let endpoint = owner.endpoint.as_ref().ok_or_else(conflict)?;
            let flows = runtime.flows.lock().expect("plugin flows lock");
            Some(
                flows
                    .get(&flow_id)
                    .filter(|flow| {
                        flow.plugin_id == id
                            && flow.provider_id == provider_id
                            && flow.expires > Instant::now()
                            && flow.revision == revision
                            && Arc::ptr_eq(endpoint, &flow.endpoint)
                    })
                    .cloned()
                    .ok_or_else(conflict)?,
            )
        };
        (provider, owner.endpoint, revision, flow)
    };
    let endpoint = match endpoint {
        Some(endpoint) => endpoint,
        None => {
            // Only auth/start can reach here; existing flows require their original endpoint.
            if !runtime.reconnect_remote(state, id).map_err(|error| {
                HttpResponse::error(
                    503,
                    format!("plugin service unavailable; retry sign-in: {error}"),
                )
            })? {
                return Err(conflict());
            }
            // Revalidate the provider after network I/O without holding the routing update lock.
            let _routing = state.routing_update.lock().expect("routing update lock");
            let (_, owner, revision) = snapshot()?;
            if revision != original_revision {
                return Err(conflict());
            }
            owner.endpoint.ok_or_else(conflict)?
        }
    };
    let mut upstream = format!("/v1/{path}");
    if polling {
        let encode = |s: &str| s.bytes().map(|b| format!("%{b:02X}")).collect::<String>();
        upstream.push_str(&format!(
            "?providerId={}&flowId={}",
            encode(&provider_id),
            encode(&flow.as_ref().unwrap().upstream_id)
        ));
    } else {
        let Json::Object(fields) = &mut input else {
            return Err(HttpResponse::error(400, "expected auth object"));
        };
        fields.insert("providerId".into(), Json::string(&provider_id));
        fields.insert("providerType".into(), Json::string(&provider.kind));
        fields.insert(
            "baseUrl".into(),
            Json::string(
                resolved_provider_base_url(&provider).map_err(|e| HttpResponse::error(400, e))?,
            ),
        );
        if let Some(flow) = &flow {
            fields.insert("flowId".into(), Json::string(&flow.upstream_id));
        }
    }
    let body = if polling {
        String::new()
    } else {
        input.encode()
    };
    let (status, mut value) = endpoint
        .json(
            &request.method,
            &upstream,
            body.as_bytes(),
            state.upstream_http_limits,
            10_000,
        )
        .map_err(|e| HttpResponse::error(502, e))?;
    let credentials = if let Json::Object(fields) = &mut value {
        fields.remove("credentials")
    } else {
        None
    };
    if client::good(status) {
        // Lock order: admin lifecycle -> routing_update -> flow map.
        let _routing = state.routing_update.lock().expect("routing update lock");
        let (_, owner, current_revision) = snapshot()?;
        let current_endpoint = owner.endpoint.ok_or_else(conflict)?;
        if current_revision != original_revision || !Arc::ptr_eq(&endpoint, &current_endpoint) {
            return Err(conflict());
        }
        if text(&value, "status") == "connected" {
            let credentials = credentials
                .filter(|v| v.as_object().is_some())
                .ok_or_else(|| HttpResponse::error(502, "missing plugin credentials"))?;
            if starting || text(&value, "providerId") != provider_id {
                return Err(conflict());
            }
            if runtime
                .flows
                .lock()
                .expect("plugin flows lock")
                .remove(&flow_id)
                .is_none()
            {
                return Err(conflict());
            }
            let mut registry = state.routing.read().expect("routing lock").clone();
            registry
                .providers
                .iter_mut()
                .find(|p| p.id == provider_id)
                .unwrap()
                .credential = credentials;
            persist_registry(state, &registry)?;
        } else if starting && text(&value, "status") == "pending" {
            let upstream_id = text(&value, "flowId").to_owned();
            if upstream_id.is_empty() || upstream_id.len() > 1024 {
                return Err(HttpResponse::error(502, "invalid plugin flow ID"));
            }
            let token = secure_random::secret().map_err(|e| HttpResponse::error(503, e))?;
            let lifetime = value
                .get("expiresIn")
                .and_then(Json::as_u64)
                .unwrap_or(600)
                .clamp(1, 1800);
            let mut flows = runtime.flows.lock().expect("plugin flows lock");
            flows
                .retain(|_, flow| flow.expires > Instant::now() && flow.provider_id != provider_id);
            if flows.len() >= MAX_FLOWS {
                return Err(HttpResponse::error(503, "too many plugin sign-ins"));
            }
            flows.insert(
                token.clone(),
                Flow {
                    plugin_id: id.into(),
                    provider_id,
                    revision: original_revision,
                    upstream_id,
                    expires: Instant::now() + Duration::from_secs(lifetime),
                    endpoint,
                },
            );
            if let Json::Object(fields) = &mut value {
                fields.insert("flowId".into(), Json::string(token));
            }
        }
    }
    Ok(proxy::json_reply(status, value))
}
