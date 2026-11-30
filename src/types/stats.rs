use crate::*;

pub(crate) struct Stats {
    pub(crate) started_at: u64,
    pub(crate) requests: AtomicU64,
    pub(crate) successes: AtomicU64,
    pub(crate) failures: AtomicU64,
    pub(crate) failovers: AtomicU64,
    pub(crate) input_tokens: AtomicU64,
    pub(crate) cached_input_tokens: AtomicU64,
    pub(crate) output_tokens: AtomicU64,
    pub(crate) cost_microusd: AtomicU64,
    pub(crate) latency_micros: AtomicU64,
    pub(crate) provider_requests: Mutex<HashMap<String, u64>>,
    pub(crate) deployment_requests: Mutex<HashMap<String, u64>>,
    pub(crate) group_requests: Mutex<HashMap<String, u64>>,
    pub(crate) failover_groups: Mutex<HashMap<String, u64>>,
}
impl Stats {
    pub(crate) fn new() -> Self {
        Self {
            started_at: unix_seconds(),
            requests: AtomicU64::new(0),
            successes: AtomicU64::new(0),
            failures: AtomicU64::new(0),
            failovers: AtomicU64::new(0),
            input_tokens: AtomicU64::new(0),
            cached_input_tokens: AtomicU64::new(0),
            output_tokens: AtomicU64::new(0),
            cost_microusd: AtomicU64::new(0),
            latency_micros: AtomicU64::new(0),
            provider_requests: Mutex::new(HashMap::new()),
            deployment_requests: Mutex::new(HashMap::new()),
            group_requests: Mutex::new(HashMap::new()),
            failover_groups: Mutex::new(HashMap::new()),
        }
    }
}
