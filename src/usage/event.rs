use crate::*;

pub(crate) struct UsageEvent {
    pub(crate) token_hash: Option<String>,
    pub(crate) provider_id: String,
    pub(crate) deployment_id: String,
    pub(crate) model: String,
    pub(crate) status: u16,
    pub(crate) latency_ms: u64,
    pub(crate) input_tokens: u64,
    pub(crate) cached_input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cost_usd: f64,
    pub(crate) metadata: UsageMetadata,
}

#[derive(Default)]
pub(crate) struct DeploymentRangeStats {
    pub(crate) provider_id: String,
    pub(crate) model: String,
    pub(crate) requests: u64,
    pub(crate) successes: u64,
    pub(crate) latency_ms: u64,
    pub(crate) input_tokens: u64,
    pub(crate) cached_input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cost_usd: f64,
}

impl DeploymentRangeStats {
    pub(crate) fn to_json(&self) -> Json {
        let mut fields = vec![
            ("requests", Json::number(self.requests)),
            ("successes", Json::number(self.successes)),
            (
                "average_latency_ms",
                Json::number(self.latency_ms.checked_div(self.requests).unwrap_or(0)),
            ),
            ("input_tokens", Json::number(self.input_tokens)),
            (
                "cached_input_tokens",
                Json::number(self.cached_input_tokens),
            ),
            ("output_tokens", Json::number(self.output_tokens)),
            (
                "output_tokens_per_second",
                Json::number(if self.latency_ms == 0 {
                    0.0
                } else {
                    self.output_tokens as f64 * 1_000.0 / self.latency_ms as f64
                }),
            ),
            ("cost_usd", Json::number(round_usd(self.cost_usd))),
        ];
        if !self.provider_id.is_empty() {
            fields.push(("provider_id", Json::string(&self.provider_id)));
        }
        if !self.model.is_empty() {
            fields.push(("model", Json::string(&self.model)));
        }
        object(fields)
    }
}
