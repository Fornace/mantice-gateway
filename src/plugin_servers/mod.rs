//! External plugin ownership and lifecycle. No registry or network work on
//! the provider hot path unless an installed server owns that provider kind.
use crate::*;
use repo::{items, text};

mod accounts;
pub(crate) use accounts::{check_account_identity, external_account, valid_plugin_id};
mod admin;
mod archive;
mod auth;
mod client;
mod lifecycle;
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
    flows: Mutex<HashMap<String, auth::Flow>>,
    observed: Mutex<HashMap<String, lifecycle::Observed>>,
}

impl ExternalPluginRuntime {
    pub(crate) fn new() -> Self {
        Self {
            lifecycle: Mutex::new(()),
            children: Mutex::new(HashMap::new()),
            endpoints: RwLock::new(HashMap::new()),
            kinds: RwLock::new(HashMap::new()),
            flows: Mutex::new(HashMap::new()),
            observed: Mutex::new(HashMap::new()),
        }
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
                        endpoint: row
                            .enabled
                            .then(|| endpoints.get(&row.id).cloned())
                            .flatten(),
                    },
                );
            }
        }
        *self.kinds.write().expect("plugin kinds lock") = kinds;
    }
}

impl plugin::ManticePlugin for ExternalPluginRuntime {
    fn on_db_open(&self, db: &Database) -> Result<(), String> {
        store::init(db)
    }

    fn on_server_start(&self, state: &Arc<AppState>) -> Result<(), String> {
        if state.generation.serving() {
            self.start_inventory(state)?;
        }
        Ok(())
    }

    fn on_deploy_activate(&self, state: &AppState) -> Result<(), String> {
        self.start_inventory(state)
    }

    fn on_server_stop(&self) {
        self.shutdown();
    }

    fn on_deploy_freeze(&self) {
        let _guard = self.lifecycle.lock().expect("plugin lifecycle lock");
        self.flows.lock().expect("plugin flows lock").clear();
    }

    fn on_routing_reload(&self, _state: &AppState, registry: &RoutingRegistry) {
        self.flows
            .lock()
            .expect("plugin flows lock")
            .retain(|_, flow| flow.matches_registry(registry));
    }

    fn on_background_tick(&self, state: &AppState) {
        if let Err(error) = self.tick(state) {
            eprintln!("plugin supervision: {error}");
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
        self.handles_account(config)
            .then(|| self.owns(config).is_some_and(|owner| owner.supports(shape)))
    }

    fn native_anthropic_request(&self, config: &ProviderConfig) -> Option<bool> {
        Some(self.owns(config)?.supports(ClientShape::Anthropic))
    }

    fn credentials_configured(&self, config: &ProviderConfig) -> Option<bool> {
        self.handles_account(config).then(|| {
            self.owns(config).is_some_and(|owner| {
                matches!(text(&owner.kind, "authMode"), "" | "none")
                    || (config
                        .credential
                        .as_object()
                        .is_some_and(|obj| !obj.is_empty())
                        && client::account(config).is_ok())
            })
        })
    }

    fn credential_editable(&self, config: &ProviderConfig) -> Option<bool> {
        self.handles_account(config).then(|| {
            self.owns(config)
                .is_some_and(|owner| text(&owner.kind, "authMode") == "credential")
        })
    }

    fn redact_credential(&self, config: &ProviderConfig) -> Option<Json> {
        self.handles_account(config).then_some(Json::Null)
    }

    fn refresh_due(&self, config: &ProviderConfig, now: u64) -> Option<bool> {
        self.handles_account(config).then(|| {
            self.owns(config)
                .is_some_and(|owner| owner.endpoint.is_some())
                && config.enabled
                && config
                    .credential
                    .get("expires_at")
                    .and_then(Json::as_u64)
                    .is_some_and(|expiry| expiry <= now.saturating_add(600))
        })
    }

    fn refresh_credential(
        &self,
        config: &mut ProviderConfig,
        limits: UpstreamHttpLimits,
    ) -> Option<Result<(), String>> {
        self.handles_account(config).then(|| {
            self.require_owner(config)?
                .endpoint()
                .and_then(|endpoint| client::refresh(endpoint, config, limits))
        })
    }

    fn discover_models(
        &self,
        config: &ProviderConfig,
        limits: UpstreamHttpLimits,
    ) -> Option<Result<Vec<DiscoveredModel>, String>> {
        self.handles_account(config)
            .then(|| client::discover(self.require_owner(config)?.endpoint()?, config, limits))
    }

    fn prepare_request(
        &self,
        input: plugin::PrepareRequest<'_>,
    ) -> Option<Result<PreparedRequest, String>> {
        self.handles_account(input.config).then(|| {
            let owner = self.require_owner(input.config)?;
            owner.endpoint()?;
            transport::prepare(input, owner.supports(input.shape))
        })
    }

    fn transport(
        &self,
        input: plugin::TransportRequest<'_>,
        alive: &mut dyn FnMut() -> bool,
    ) -> Option<plugin::TransportResult> {
        if !transport::is_execution(input.prepared) {
            return None;
        }
        Some(
            self.require_owner(input.config)
                .and_then(|owner| owner.endpoint().cloned())
                .map_err(upstream_http::Error::InvalidRequest)
                .and_then(|endpoint| transport::buffered(input, &endpoint, alive)),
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
        Some(
            self.require_owner(input.config)
                .and_then(|owner| owner.endpoint().cloned())
                .map_err(upstream_http::Error::InvalidRequest)
                .and_then(|endpoint| transport::stream(input, &endpoint, on_chunk)),
        )
    }
}
