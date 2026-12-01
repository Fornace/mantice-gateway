//! External plugin ownership and lifecycle. No registry or network work on
//! the provider hot path unless an installed server owns that provider kind.
use crate::*;
use repo::{items, text};

mod admin;
mod archive;
mod client;
mod proxy;
mod repo;
mod store;
mod supervisor;
pub(crate) mod transport;

#[derive(Clone)]
struct Owner {
    id: String,
    kind: Json,
    endpoint: Option<Arc<client::Endpoint>>,
}

impl Owner {
    fn endpoint(&self) -> Result<&client::Endpoint, String> {
        self.endpoint
            .as_deref()
            .ok_or_else(|| "plugin server is not running".into())
    }

    fn supports(&self, shape: ClientShape) -> bool {
        transport::shape_name(shape).is_some_and(|shape| {
            items(&self.kind, "supportsShapes")
                .iter()
                .any(|entry| entry.as_str() == Some(shape))
        })
    }
}

pub(crate) struct ExternalPluginRuntime {
    lifecycle: Mutex<()>,
    children: Mutex<HashMap<String, supervisor::RunningChild>>,
    endpoints: RwLock<HashMap<String, Arc<client::Endpoint>>>,
    kinds: RwLock<HashMap<String, Owner>>,
}

impl ExternalPluginRuntime {
    pub(crate) fn new() -> Self {
        Self {
            lifecycle: Mutex::new(()),
            children: Mutex::new(HashMap::new()),
            endpoints: RwLock::new(HashMap::new()),
            kinds: RwLock::new(HashMap::new()),
        }
    }

    fn owns(&self, config: &ProviderConfig) -> Option<Owner> {
        self.kinds
            .read()
            .expect("plugin kinds lock")
            .get(&config.kind)
            .cloned()
    }

    fn endpoint(&self, id: &str) -> Option<Arc<client::Endpoint>> {
        self.endpoints
            .read()
            .expect("plugin endpoints lock")
            .get(id)
            .cloned()
    }

    fn check_kinds(
        &self,
        rows: &[store::Installed],
        id: &str,
        manifest: &Json,
    ) -> Result<(), String> {
        for kind in items(manifest, "providerTypes") {
            let kind_id = text(kind, "id");
            if [
                "openai",
                "anthropic",
                "gemini",
                "bedrock",
                "elevenlabs",
                "cartesia",
                "fal",
                "minimax",
            ]
            .contains(&kind_id)
                || rows.iter().filter(|row| row.id != id).any(|row| {
                    items(&row.manifest, "providerTypes")
                        .iter()
                        .any(|kind| text(kind, "id") == kind_id)
                })
            {
                return Err(format!("provider type {kind_id} is already owned"));
            }
        }
        Ok(())
    }

    fn publish(&self, rows: &[store::Installed]) {
        let endpoints = self.endpoints.read().expect("plugin endpoints lock");
        let mut kinds = HashMap::new();
        for row in rows {
            for kind in items(&row.manifest, "providerTypes") {
                kinds.insert(
                    text(kind, "id").into(),
                    Owner {
                        id: row.id.clone(),
                        kind: kind.clone(),
                        endpoint: endpoints.get(&row.id).cloned(),
                    },
                );
            }
        }
        *self.kinds.write().expect("plugin kinds lock") = kinds;
    }

    fn stop(&self, id: &str) {
        self.endpoints
            .write()
            .expect("plugin endpoints lock")
            .remove(id);
        for owner in self.kinds.write().expect("plugin kinds lock").values_mut() {
            if owner.id == id {
                owner.endpoint = None;
            }
        }
        let child = self
            .children
            .lock()
            .expect("plugin children lock")
            .remove(id);
        drop(child);
    }

    fn ready(
        &self,
        row: &store::Installed,
        endpoint: client::Endpoint,
        child: Option<supervisor::RunningChild>,
    ) {
        if let Some(child) = child {
            self.children
                .lock()
                .expect("plugin children lock")
                .insert(row.id.clone(), child);
        }
        self.endpoints
            .write()
            .expect("plugin endpoints lock")
            .insert(row.id.clone(), Arc::new(endpoint));
    }

    fn launch(&self, state: &AppState, row: &mut store::Installed, rows: &[store::Installed]) {
        self.stop(&row.id);
        row.updated_at = unix_seconds();
        row.last_error.clear();
        row.status = "stopped".into();
        if !row.enabled {
            return;
        }
        match supervisor::start(&state.db, row, state.upstream_http_limits).and_then(
            |(endpoint, manifest, child)| {
                self.check_kinds(rows, &row.id, &manifest)?;
                Ok((endpoint, manifest, child))
            },
        ) {
            Ok((endpoint, manifest, child)) => {
                row.status = "healthy".into();
                row.manifest = manifest;
                self.ready(row, endpoint, child);
            }
            Err(error) => {
                row.status = "error".into();
                row.last_error = error;
            }
        }
    }
}

impl plugin::ManticePlugin for ExternalPluginRuntime {
    fn on_db_open(&self, db: &Database) -> Result<(), String> {
        store::init(db)
    }

    fn on_server_start(&self, state: &Arc<AppState>) -> Result<(), String> {
        let _guard = self.lifecycle.lock().expect("plugin lifecycle lock");
        let mut rows = store::installed(&state.db)?;
        for index in 0..rows.len() {
            let mut row = rows[index].clone();
            self.launch(state, &mut row, &rows);
            if state.generation.control_writes_enabled() {
                store::save_plugin(&state.db, &row)?;
            }
            rows[index] = row;
        }
        self.publish(&rows);
        Ok(())
    }

    fn on_server_stop(&self) {
        let _guard = self.lifecycle.lock().expect("plugin lifecycle lock");
        self.kinds.write().expect("plugin kinds lock").clear();
        self.endpoints
            .write()
            .expect("plugin endpoints lock")
            .clear();
        self.children.lock().expect("plugin children lock").clear();
    }

    fn on_background_tick(&self, state: &AppState) {
        let Ok(_guard) = self.lifecycle.try_lock() else {
            return;
        };
        if state.shutting_down.load(Ordering::Relaxed) {
            return;
        }
        let dead: Vec<_> = self
            .children
            .lock()
            .expect("plugin children lock")
            .iter_mut()
            .filter_map(|(id, child)| child.exited().then(|| id.clone()))
            .collect();
        for id in &dead {
            self.stop(id);
        }
        if dead.is_empty() {
            return;
        }
        let update = || -> Result<(), String> {
            for mut row in store::installed(&state.db)? {
                if dead.contains(&row.id) {
                    row.status = "error".into();
                    row.last_error = "plugin child exited".into();
                    row.updated_at = unix_seconds();
                    store::save_plugin(&state.db, &row)?;
                }
            }
            Ok(())
        };
        if let Err(error) = update() {
            eprintln!("plugin child status: {error}");
        }
    }

    fn handle_admin(
        &self,
        state: &Arc<AppState>,
        request: &HttpRequest,
        path: &str,
    ) -> Option<HttpResponse> {
        admin::handle(self, state, request, path)
    }

    fn handle_public_route(
        &self,
        _state: &Arc<AppState>,
        request: &HttpRequest,
        path: &str,
    ) -> Option<HttpResponse> {
        proxy::asset(self, request, path)
    }

    fn provider_supports_shape(&self, config: &ProviderConfig, shape: ClientShape) -> Option<bool> {
        Some(self.owns(config)?.supports(shape))
    }

    fn native_anthropic_request(&self, config: &ProviderConfig) -> Option<bool> {
        Some(self.owns(config)?.supports(ClientShape::Anthropic))
    }

    fn credentials_configured(&self, config: &ProviderConfig) -> Option<bool> {
        let owner = self.owns(config)?;
        Some(
            owner.endpoint.is_some()
                && (matches!(text(&owner.kind, "authMode"), "" | "none")
                    || config
                        .credential
                        .as_object()
                        .is_some_and(|obj| !obj.is_empty())),
        )
    }

    fn credential_editable(&self, config: &ProviderConfig) -> Option<bool> {
        Some(text(&self.owns(config)?.kind, "authMode") == "credential")
    }

    fn redact_credential(&self, config: &ProviderConfig) -> Option<Json> {
        self.owns(config)?;
        Some(Json::Null)
    }

    fn refresh_due(&self, config: &ProviderConfig, now: u64) -> Option<bool> {
        let owner = self.owns(config)?;
        Some(
            owner.endpoint.is_some()
                && config.enabled
                && config
                    .credential
                    .get("expires_at")
                    .and_then(Json::as_u64)
                    .is_some_and(|expiry| expiry <= now.saturating_add(60)),
        )
    }

    fn refresh_credential(
        &self,
        config: &mut ProviderConfig,
        limits: UpstreamHttpLimits,
    ) -> Option<Result<(), String>> {
        let owner = self.owns(config)?;
        Some(
            owner
                .endpoint()
                .and_then(|endpoint| client::refresh(endpoint, config, limits)),
        )
    }

    fn discover_models(
        &self,
        config: &ProviderConfig,
        limits: UpstreamHttpLimits,
    ) -> Option<Result<Vec<DiscoveredModel>, String>> {
        let owner = self.owns(config)?;
        Some(
            owner
                .endpoint()
                .and_then(|endpoint| client::discover(endpoint, config, limits)),
        )
    }

    fn prepare_request(
        &self,
        input: plugin::PrepareRequest<'_>,
    ) -> Option<Result<PreparedRequest, String>> {
        let owner = self.owns(input.config)?;
        Some(
            owner
                .endpoint()
                .and_then(|_| transport::prepare(input, owner.supports(input.shape))),
        )
    }

    fn transport(
        &self,
        input: plugin::TransportRequest<'_>,
        alive: &mut dyn FnMut() -> bool,
    ) -> Option<plugin::TransportResult> {
        if !transport::is_execution(input.prepared) {
            return None;
        }
        let owner = self.owns(input.config)?;
        Some(
            owner
                .endpoint()
                .map_err(upstream_http::Error::InvalidRequest)
                .and_then(|endpoint| transport::buffered(input, endpoint, alive)),
        )
    }

    fn transport_stream(
        &self,
        input: plugin::TransportRequest<'_>,
        on_chunk: &mut dyn FnMut(upstream_http::StreamEvent) -> upstream_http::StreamControl,
    ) -> Option<plugin::TransportResult> {
        if !transport::is_execution(input.prepared) {
            return None;
        }
        let owner = self.owns(input.config)?;
        Some(
            owner
                .endpoint()
                .map_err(upstream_http::Error::InvalidRequest)
                .and_then(|endpoint| transport::stream(input, endpoint, on_chunk)),
        )
    }
}
