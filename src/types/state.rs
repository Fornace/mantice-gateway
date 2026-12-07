use crate::*;

#[derive(Clone)]
pub(crate) struct AdminCredentials {
    pub(crate) username: String,
    pub(crate) password_hash: String,
    pub(crate) token_hash: String,
    pub(crate) setup_required: bool,
}

pub struct AppState {
    pub db: Database,
    pub(crate) quota_writer: token_admission::writer::Writer,
    pub live_events: live_events::LiveEventHub,
    pub providers: RwLock<Vec<Arc<Provider>>>,
    pub(crate) deployments: RwLock<Vec<Arc<Deployment>>>,
    pub routing: RwLock<RoutingRegistry>,
    pub routing_update: Mutex<()>,
    pub(crate) tokens: RwLock<HashMap<String, TokenQuota>>,
    pub(crate) admin_auth: RwLock<AdminCredentials>,
    pub(crate) allow_fresh_install: bool,
    pub(crate) setup_token_hash: Option<String>,
    pub(crate) session_ttl: u64,
    pub(crate) allow_anonymous: bool,
    pub(crate) discovery_ttl: u64,
    pub(crate) request_read_timeouts: HttpReadTimeouts,
    pub upstream_connect_timeout_ms: u64,
    pub upstream_http_limits: UpstreamHttpLimits,
    pub(crate) route_failure_ttl: u64,
    pub(crate) route_throttle_ttl: u64,
    pub(crate) route_wait_budget: u64,
    pub route_circuits: Mutex<HashMap<RouteKey, RouteCircuit>>,
    pub(crate) video_tasks: video_tasks::VideoTaskMap,
    pub(crate) media_tasks: media_tasks::MediaTaskMap,
    pub(crate) circuit_writer: route_failure_events::CircuitWriter,
    pub(crate) stats: Stats,
    pub(crate) request_sequence: AtomicU64,
    pub(crate) inference_admission: Arc<InferenceAdmission>,
    pub(crate) generation: GenerationState,
    pub shutting_down: AtomicBool,
    pub(crate) build_id: String,
}

impl AppState {
    pub fn background_enabled(&self) -> bool {
        self.generation.background_enabled()
    }
    pub fn shutdown_requested(&self) -> bool {
        self.shutting_down.load(Ordering::Relaxed) || SHUTDOWN_REQUESTED.load(Ordering::Relaxed)
    }
}
