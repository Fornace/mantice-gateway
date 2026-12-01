use crate::*;

#[derive(Clone, Debug)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub protocol: String,
    pub base_url: String,
    pub auth_kind: String,
    pub credential: Json,
    pub plugin_id: Option<String>,
    pub adapters: BTreeMap<String, Json>,
    pub timeout_ms: u64,
    pub enabled: bool,
    /// Attribution label for user-contributed accounts (federated join).
    /// Metadata, not routing shape: excluded from the revision hash like
    /// credentials, so relabeling never conflicts with an open editor.
    pub owner: Option<String>,
}

#[derive(Clone, Debug)]
pub struct DeploymentConfig {
    pub id: String,
    pub provider_id: String,
    pub model_group: String,
    pub upstream_model: String,
    pub priority: u64,
    pub weight: u64,
    pub enabled: bool,
    pub input_cost_per_token: f64,
    pub cached_input_cost_per_token: f64,
    pub output_cost_per_token: f64,
    pub batch_pricing: Option<TokenPrices>,
    pub idle_hours: Option<IdleHours>,
    pub params: Json,
}

#[derive(Clone, Debug)]
pub struct ModelGroup {
    pub name: String,
    pub mode: String,
    pub enabled: bool,
    pub public: bool,
    pub auto_optimize: bool,
}

#[derive(Clone, Debug, Default)]
pub struct RoutingRegistry {
    pub providers: Vec<ProviderConfig>,
    pub deployments: Vec<DeploymentConfig>,
    pub model_groups: Vec<ModelGroup>,
    pub aliases: BTreeMap<String, String>,
    pub fallbacks: BTreeMap<String, Vec<String>>,
}
