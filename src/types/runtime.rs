use crate::*;

#[derive(Default)]
pub(crate) struct ProviderHealth {
    pub(crate) inflight: u64,
    pub(crate) failures: u64,
    pub(crate) successes: u64,
    pub(crate) ewma_micros: u64,
    pub(crate) circuit_open_until: u64,
    pub(crate) last_discovery: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteCircuit {
    pub(crate) open_until: u64,
    pub(crate) updated_at: u64,
    pub(crate) probe_inflight: bool,
    pub(crate) failures: u64,
    pub last_status: u16,
    pub(crate) last_error: String,
    pub(crate) failure_class: RouteFailureClass,
    /// Provider-declared recovery time when it is trustworthy and absolute.
    pub(crate) recovery_at: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RouteFailureClass {
    QuotaExhausted,
    RateLimited,
    /// Authenticated but not entitled to the model. No wait fixes it.
    Entitlement,
    Transport,
    Upstream5xx,
    #[default]
    UpstreamOther,
}

impl RouteFailureClass {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::QuotaExhausted => "quota_exhausted",
            Self::RateLimited => "rate_limited",
            Self::Entitlement => "entitlement",
            Self::Transport => "transport",
            Self::Upstream5xx => "upstream_5xx",
            Self::UpstreamOther => "upstream_other",
        }
    }

    pub(crate) fn is_waitable(self) -> bool {
        matches!(
            self,
            Self::RateLimited | Self::Transport | Self::Upstream5xx
        )
    }

    pub(crate) fn from_str(value: &str) -> Self {
        match value {
            "quota_exhausted" => Self::QuotaExhausted,
            "rate_limited" => Self::RateLimited,
            "entitlement" => Self::Entitlement,
            "transport" => Self::Transport,
            "upstream_5xx" => Self::Upstream5xx,
            _ => Self::UpstreamOther,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FailureClassCounts {
    pub(crate) quota_exhausted: u64,
    pub(crate) rate_limited: u64,
    pub(crate) entitlement: u64,
    pub(crate) transport: u64,
    pub(crate) upstream_5xx: u64,
    pub(crate) upstream_other: u64,
}

impl FailureClassCounts {
    pub(crate) fn record(&mut self, class: RouteFailureClass) {
        let count = match class {
            RouteFailureClass::QuotaExhausted => &mut self.quota_exhausted,
            RouteFailureClass::RateLimited => &mut self.rate_limited,
            RouteFailureClass::Entitlement => &mut self.entitlement,
            RouteFailureClass::Transport => &mut self.transport,
            RouteFailureClass::Upstream5xx => &mut self.upstream_5xx,
            RouteFailureClass::UpstreamOther => &mut self.upstream_other,
        };
        *count = count.saturating_add(1);
    }
}

pub type RouteKey = (String, String);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DeliveryStrategy {
    #[default]
    Native,
    BufferedToStream,
    StreamToBuffered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestHealthOutcome {
    Success,
    Failure,
    CapabilityMiss,
    Neutral,
}

pub struct Provider {
    pub config: RwLock<ProviderConfig>,
    pub(crate) compiled_adapters: BTreeMap<String, Arc<provider_adapters::CompiledAdapter>>,
    pub(crate) health: Arc<Mutex<ProviderHealth>>,
}

pub struct Deployment {
    pub config: DeploymentConfig,
    pub(crate) health: Arc<Mutex<ProviderHealth>>,
}

#[derive(Clone)]
pub struct Candidate {
    pub(crate) provider: Arc<Provider>,
    pub deployment: Arc<Deployment>,
    pub(crate) group: String,
    pub(crate) failover_depth: u64,
    pub(crate) capability_limit: Option<u64>,
    /// Advertised input limit for this route's model card, when known.
    /// Kept on the candidate so terminal size errors can report the best
    /// limit that was actually eligible for this request.
    pub(crate) input_limit: Option<u64>,
    pub(crate) delivery: DeliveryStrategy,
}

#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) allowed_models: Vec<String>,
    pub(crate) max_budget_usd: f64,
    pub(crate) spend_usd: f64,
    pub(crate) budget_window_seconds: u64,
    pub(crate) budget_reset_at: u64,
    pub(crate) request_limit: u64,
    pub(crate) requests_used: u64,
    pub(crate) created_at: u64,
}
