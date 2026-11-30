use super::*;

#[derive(Clone, Default)]
pub(super) struct Activity {
    pub(super) recorded_requests: u64,
    pub(super) successes: u64,
    pub(super) failures: u64,
    pub(super) latency_ms: u64,
    pub(super) input_tokens: u64,
    pub(super) output_tokens: u64,
    pub(super) cost_usd: f64,
    pub(super) last_seen_at: u64,
    pub(super) circuit_open_events: u64,
    pub(super) circuit_triggering_requests: u64,
    pub(super) last_circuit_at: u64,
    pub(super) provider_requests: BTreeMap<String, u64>,
    pub(super) model_requests: BTreeMap<String, u64>,
    pub(super) circuit_provider_events: BTreeMap<String, u64>,
    pub(super) circuit_model_events: BTreeMap<String, u64>,
    pub(super) circuit_reasons: BTreeMap<String, u64>,
}

impl Activity {
    pub(super) fn merge(&mut self, other: &Self) {
        self.recorded_requests = self
            .recorded_requests
            .saturating_add(other.recorded_requests);
        self.successes = self.successes.saturating_add(other.successes);
        self.failures = self.failures.saturating_add(other.failures);
        self.latency_ms = self.latency_ms.saturating_add(other.latency_ms);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cost_usd += other.cost_usd;
        self.last_seen_at = self.last_seen_at.max(other.last_seen_at);
        self.circuit_open_events = self
            .circuit_open_events
            .saturating_add(other.circuit_open_events);
        self.circuit_triggering_requests = self
            .circuit_triggering_requests
            .saturating_add(other.circuit_triggering_requests);
        self.last_circuit_at = self.last_circuit_at.max(other.last_circuit_at);
        merge_counts(&mut self.provider_requests, &other.provider_requests);
        merge_counts(&mut self.model_requests, &other.model_requests);
        merge_counts(
            &mut self.circuit_provider_events,
            &other.circuit_provider_events,
        );
        merge_counts(&mut self.circuit_model_events, &other.circuit_model_events);
        merge_counts(&mut self.circuit_reasons, &other.circuit_reasons);
    }

    pub(super) fn to_json(&self) -> Json {
        object([
            ("recorded_requests", Json::number(self.recorded_requests)),
            ("successes", Json::number(self.successes)),
            ("failures", Json::number(self.failures)),
            (
                "average_latency_ms",
                Json::number(
                    self.latency_ms
                        .checked_div(self.recorded_requests)
                        .unwrap_or(0),
                ),
            ),
            ("input_tokens", Json::number(self.input_tokens)),
            ("output_tokens", Json::number(self.output_tokens)),
            ("cost_usd", Json::number(round_usd(self.cost_usd))),
            ("last_seen_at", optional_timestamp(self.last_seen_at)),
            (
                "circuit_open_events",
                Json::number(self.circuit_open_events),
            ),
            (
                "circuit_triggering_requests",
                Json::number(self.circuit_triggering_requests),
            ),
            ("last_circuit_at", optional_timestamp(self.last_circuit_at)),
            ("provider_requests", counts_json(&self.provider_requests)),
            ("model_requests", counts_json(&self.model_requests)),
            (
                "circuit_provider_events",
                counts_json(&self.circuit_provider_events),
            ),
            (
                "circuit_model_events",
                counts_json(&self.circuit_model_events),
            ),
            ("circuit_reasons", counts_json(&self.circuit_reasons)),
        ])
    }
}

pub(super) fn fingerprint(hash: &str) -> String {
    hash.chars().take(12).collect()
}

pub(super) fn token_json(hash: &str, quota: &TokenQuota, usage: &Activity) -> Json {
    object([
        ("fingerprint", Json::string(fingerprint(hash))),
        ("user_id", Json::string(&quota.user_id)),
        ("label", Json::string(&quota.label)),
        (
            "allowed_models",
            Json::Array(quota.allowed_models.iter().map(Json::string).collect()),
        ),
        ("request_limit", Json::number(quota.request_limit)),
        ("token_limit", Json::number(quota.token_limit)),
        ("requests_used", Json::number(quota.requests_used)),
        ("tokens_used", Json::number(quota.tokens_used)),
        ("window_start", Json::number(quota.window_start)),
        ("window_seconds", Json::number(quota.window_seconds)),
        ("max_budget_usd", Json::number(quota.max_budget_usd)),
        ("spend_usd", Json::number(quota.spend_usd)),
        (
            "budget_window_seconds",
            Json::number(quota.budget_window_seconds),
        ),
        ("budget_reset_at", Json::number(quota.budget_reset_at)),
        ("expires_at", Json::number(quota.expires_at)),
        ("enabled", Json::Bool(quota.enabled)),
        ("usage", usage.to_json()),
    ])
}

fn merge_counts(target: &mut BTreeMap<String, u64>, source: &BTreeMap<String, u64>) {
    for (key, count) in source {
        *target.entry(key.clone()).or_default() += count;
    }
}

fn counts_json(counts: &BTreeMap<String, u64>) -> Json {
    Json::Object(
        counts
            .iter()
            .map(|(key, count)| (key.clone(), Json::number(*count)))
            .collect(),
    )
}

fn optional_timestamp(value: u64) -> Json {
    if value == 0 {
        Json::Null
    } else {
        Json::number(value)
    }
}
