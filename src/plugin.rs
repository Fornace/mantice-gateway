//! Typed extension points for an embedded Mantice gateway.
//!
//! Optional hooks are tried in registration order. A handled error is final,
//! just like a handled success. Notifications run in order, and page assets
//! and route preferences are accumulated in that same order.

use crate::*;

mod transport;
mod ui;
pub use transport::*;
pub use ui::*;

/// Hooks that return `None` leave the core behavior unchanged. Lifecycle and
/// registry validation hooks return an error to abort the enclosing operation.
#[derive(Default)]
pub struct NoopPlugin;

/// Ordered composition; first handler wins for optional hooks.
#[derive(Default)]
pub struct CompositePlugin {
    plugins: Vec<Arc<dyn ManticePlugin>>,
}

impl CompositePlugin {
    pub fn new(plugins: impl IntoIterator<Item = Arc<dyn ManticePlugin>>) -> Self {
        Self {
            plugins: plugins.into_iter().collect(),
        }
    }
}

// Keep the default and composite behavior in a single declaration per hook.
macro_rules! hooks {
    (
        optional { $($(#[$doc:meta])* fn $optional:ident($($arg:ident: $ty:ty),*) -> $out:ty;)* }
        notify { $(fn $notify:ident($($n:ident: $nt:ty),*);)* }
        fallible { $(fn $fallible:ident($($f:ident: $ft:ty),*);)* }
        collect { $(fn $collect:ident($($c:ident: $ct:ty),*) -> $item:ty;)* }
    ) => {
        pub trait ManticePlugin: Send + Sync + 'static {
            $($(#[$doc])* fn $optional(&self, $($arg: $ty),*) -> Option<$out> { None })*
            $(fn $notify(&self, $($n: $nt),*) {})*
            $(fn $fallible(&self, $($f: $ft),*) -> Result<(), String> { Ok(()) })*
            $(fn $collect(&self, $($c: $ct),*) -> Vec<$item> { Vec::new() })*
        }
        impl ManticePlugin for CompositePlugin {
            $(fn $optional(&self, $($arg: $ty),*) -> Option<$out> {
                self.plugins.iter().find_map(|plugin| plugin.$optional($($arg),*))
            })*
            $(fn $notify(&self, $($n: $nt),*) {
                for plugin in &self.plugins { plugin.$notify($($n),*); }
            })*
            $(fn $fallible(&self, $($f: $ft),*) -> Result<(), String> {
                self.plugins.iter().try_for_each(|plugin| plugin.$fallible($($f),*))
            })*
            $(fn $collect(&self, $($c: $ct),*) -> Vec<$item> {
                self.plugins.iter().flat_map(|plugin| plugin.$collect($($c),*)).collect()
            })*
        }
    };
}

hooks! {
    optional {
        fn command(_args: &[String]) -> Result<(), String>;
        /// Runs only after core admin authorization.
        fn handle_admin(_state: &Arc<AppState>, _request: &HttpRequest, _path: &str) -> HttpResponse;
        /// Public handlers own method, request and credential validation.
        fn handle_public_route(_state: &Arc<AppState>, _request: &HttpRequest, _path: &str) -> HttpResponse;
        fn extra_ui_asset(_path: &str) -> UiAsset;
        fn discover_models(_config: &ProviderConfig, _limits: UpstreamHttpLimits) -> Result<Vec<DiscoveredModel>, String>;
        fn provider_adapter(_config: &ProviderConfig, _model: &str) -> Arc<provider_adapters::CompiledAdapter>;
        fn credential_owner(_registry: &RoutingRegistry, _id: &str) -> Result<String, String>;
        fn resolve_credential(_registry: &RoutingRegistry, _id: &str) -> Result<ProviderConfig, String>;
        fn selected_credential(_registry: &RoutingRegistry, _provider: &ProviderConfig, _deployment: &DeploymentConfig) -> Result<ProviderConfig, String>;
        /// Return only public topology metadata, never credential material.
        fn redact_credential(_provider: &ProviderConfig) -> Json;
        fn account_identity(_provider: &ProviderConfig, _deployment: Option<&DeploymentConfig>) -> String;
        fn session_identity(_provider: &ProviderConfig) -> Json;
        fn credential_editable(_config: &ProviderConfig) -> bool;
        fn credentials_configured(_config: &ProviderConfig) -> bool;
        fn apply_auth(_config: &ProviderConfig, _headers: &mut Vec<(String, String)>) -> Result<(), String>;
        fn refresh_expiry(_config: &ProviderConfig, _issued: u64, _expires: u64) -> u64;
        fn refresh_due(_config: &ProviderConfig, _now: u64) -> bool;
        fn refresh_credential(_config: &mut ProviderConfig, _limits: UpstreamHttpLimits) -> Result<(), String>;
        fn federated_join(_state: &AppState, _body: &[u8]) -> HttpResponse;
        fn reset_quota(_state: &AppState, _provider: &ProviderConfig, _deployment: Option<&DeploymentConfig>) -> bool;
        fn quota_reset_at(_state: &AppState, _provider: &ProviderConfig, _model: &str) -> u64;
        fn prepare_request(_input: PrepareRequest<'_>) -> Result<PreparedRequest, String>;
        fn native_anthropic_request(_config: &ProviderConfig) -> bool;
        fn transport(_input: TransportRequest<'_>, _alive: &mut dyn FnMut() -> bool) -> TransportResult;
        fn transport_stream(_input: TransportRequest<'_>, _on_chunk: &mut dyn FnMut(upstream_http::StreamEvent) -> upstream_http::StreamControl) -> TransportResult;
        fn stream_transform(_prepared: &PreparedRequest, _shape: ClientShape, _model: &str) -> Box<dyn StreamTransform>;
        fn supports_stream_transform(_prepared: &PreparedRequest, _shape: ClientShape) -> bool;
        fn response_shape(_shape: &str) -> &'static str;
        fn response_payload(_shape: &str, _value: &Json) -> Result<Json, String>;
        fn usable_content(_prepared: &PreparedRequest, _body: &[u8]) -> bool;
        fn classify_response(_config: &ProviderConfig, _response: &CurlResponse) -> RequestHealthOutcome;
        fn retry_rejection(_state: &AppState, _config: &ProviderConfig, _response: &CurlResponse) -> Result<Arc<Provider>, String>;
        fn timeout_ms(_config: &ProviderConfig, _model: &str, _configured_ms: u64) -> u64;
        fn provider_supports_shape(_config: &ProviderConfig, _shape: ClientShape) -> bool;
        fn allows_native_batch(_config: &ProviderConfig) -> bool;
        fn translates_multipart(_config: &ProviderConfig, _shape: ClientShape) -> bool;
        fn image_eligible(_config: &ProviderConfig, _deployment: &DeploymentConfig, _body: &Json) -> bool;
        fn check_image(_candidate: &Candidate, _prepared: &PreparedRequest, _body: &Json) -> Result<(), String>;
        fn image_capabilities(_config: &ProviderConfig, _model: &str) -> Json;
        fn model_class(_group: &ModelGroup) -> &'static str;
        fn model_reasoning_note(_model: &str) -> &'static str;
        fn prepared_effort(_prepared: &PreparedRequest) -> String;
        fn canonical_route_effort(_group: &str) -> &'static str;
        fn is_vision_probe_route(_group: &str) -> bool;
        fn custom_probe_provider(_state: &AppState, _deployment: &DeploymentConfig) -> HttpResponse;
        fn custom_adapter_probe(_state: &AppState, _config: &ProviderConfig, _model: &str, _mode: &str) -> Result<AdapterProbe, String>;
        fn response_evidence(_response: &CurlResponse) -> Json;
    }
    notify {
        fn normalize_upstream(_shape: &str, _response: &mut CurlResponse);
        fn on_routing_reload(_state: &AppState, _registry: &RoutingRegistry);
        fn on_server_stop();
        fn on_deploy_freeze();
        fn on_background_tick(_state: &AppState);
        fn on_rejection(_config: &ProviderConfig, _deployment: &DeploymentConfig, _response: &CurlResponse);
    }
    fallible {
        fn on_db_open(_db: &Database);
        fn on_server_start(_state: &Arc<AppState>);
        fn on_deploy_activate(_state: &AppState);
        fn on_provider_deleted(_state: &AppState, _id: &str);
        fn validate_routing(_registry: &RoutingRegistry);
    }
    collect {
        fn extra_page_scripts(_page: UiPage) -> &'static str;
        fn extra_page_styles(_page: UiPage) -> &'static str;
        fn preferred_judge_routes() -> &'static str;
    }
}

impl ManticePlugin for NoopPlugin {}

static PLUGIN: OnceLock<Arc<dyn ManticePlugin>> = OnceLock::new();
static NOOP: NoopPlugin = NoopPlugin;

/// Install once per process, before opening the database or starting workers.
pub fn install_plugin(plugin: Arc<dyn ManticePlugin>) -> Result<(), String> {
    PLUGIN
        .set(plugin)
        .map_err(|_| "Mantice plugin already installed".into())
}

pub(crate) fn install_default_plugin(plugin: Arc<dyn ManticePlugin>) {
    // Preserve embedders that install their plugin explicitly before run().
    PLUGIN.get_or_init(|| Arc::new(CompositePlugin::new([plugin])));
}

pub fn active_plugin() -> &'static dyn ManticePlugin {
    PLUGIN.get().map_or(&NOOP, Arc::as_ref)
}
