#[derive(Clone)]
pub(crate) struct TokenQuota {
    pub(crate) user_id: String,
    pub(crate) label: String,
    pub(crate) allowed_models: Vec<String>,
    pub(crate) request_limit: u64,
    pub(crate) token_limit: u64,
    pub(crate) requests_used: u64,
    pub(crate) tokens_used: u64,
    pub(crate) window_start: u64,
    pub(crate) window_seconds: u64,
    pub(crate) max_budget_usd: f64,
    pub(crate) spend_usd: f64,
    pub(crate) budget_window_seconds: u64,
    pub(crate) budget_reset_at: u64,
    pub(crate) expires_at: u64,
    pub(crate) enabled: bool,
}
