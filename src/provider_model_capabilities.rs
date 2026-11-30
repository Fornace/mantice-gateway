//! Provider-scoped model capabilities discovered from upstream catalogues.
//! Adapters normalize only fields their protocol actually defines. The last
//! successful complete listing is retained when a refresh fails.

use crate::*;

#[derive(Clone)]
pub struct DiscoveredModel {
    pub id: String,
    pub reasoning: Option<Json>,
}

impl DiscoveredModel {
    pub fn id(id: String) -> Self {
        Self {
            id,
            reasoning: None,
        }
    }
}

type Cache = HashMap<(String, String), Json>;

fn cache() -> &'static RwLock<Cache> {
    static CACHE: OnceLock<RwLock<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub fn discovered_reasoning(provider: &str, model: &str) -> Option<Json> {
    cache()
        .read()
        .expect("provider model capability lock")
        .get(&(provider.to_string(), model.to_string()))
        .cloned()
}

pub fn publish_provider_models(provider: &str, models: &[DiscoveredModel]) {
    let mut rows = cache().write().expect("provider model capability lock");
    rows.retain(|(owner, _), _| owner != provider);
    for model in models {
        if let Some(reasoning) = &model.reasoning {
            rows.insert((provider.to_string(), model.id.clone()), reasoning.clone());
        }
    }
}

pub fn load_provider_model_capabilities(database: &Database) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection
        .prepare("SELECT provider_id,model_id,reasoning FROM provider_model_capabilities")?;
    let mut rows = HashMap::new();
    while statement.step()? == SQLITE_ROW {
        let provider = statement.text(0);
        let model = statement.text(1);
        let reasoning = Json::parse(statement.text(2).as_bytes())?;
        if reasoning.as_object().is_none() {
            return Err(format!(
                "invalid discovered reasoning for {provider}/{model}"
            ));
        }
        rows.insert((provider, model), reasoning);
    }
    *cache().write().expect("provider model capability lock") = rows;
    Ok(())
}

/// Explicit deployment cards remain authoritative. Otherwise a provider's
/// current, exact model capability overrides a generic or inherited profile.
pub fn resolved_reasoning(params: &Json, provider: &str, model: &str) -> Json {
    if let Some(profile) = params.get("reasoning_profile") {
        return profile.clone();
    }
    let card = effective_model_card(params, model);
    if configured_model_card(params).is_none()
        && let Some(reasoning) = discovered_reasoning(provider, model)
    {
        return reasoning;
    }
    card.get("reasoning")
        .cloned()
        .unwrap_or_else(|| reasoning_profile(model))
}

pub fn provider_model_card(params: &Json, provider: &str, model: &str) -> Json {
    let mut card = effective_model_card(params, model);
    let reasoning = resolved_reasoning(params, provider, model);
    if let Json::Object(fields) = &mut card {
        if matches!(
            reasoning.get("mode").and_then(Json::as_str),
            Some("hybrid" | "always_on")
        ) && let Some(Json::Object(capabilities)) = fields.get_mut("capabilities")
        {
            capabilities.insert("reasoning".into(), Json::Bool(true));
        }
        fields.insert("reasoning".to_string(), reasoning);
    }
    card
}
