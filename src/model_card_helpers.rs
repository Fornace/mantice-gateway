use crate::*;
pub(crate) const DEFAULT_OUTPUT_TOKENS: u64 = 4096;

/* Cursor grok ids embed the thinking tier (cursor-grok-4.6-high); strip the
cursor- prefix and tier suffix so family matching sees grok-4.6. */
pub(crate) fn normalize_family(mut model: &str) -> &str {
    model = model.strip_prefix("cursor-").unwrap_or(model);
    for suffix in [
        "-low-fast",
        "-medium-fast",
        "-xhigh",
        "-low",
        "-medium",
        "-high",
        "-fast",
    ] {
        if let Some(base) = model.strip_suffix(suffix) {
            return base;
        }
    }
    model
}

pub fn supports_gemini_xhigh(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    let family = normalize_family(&lower);
    family.starts_with("gemini-4-neon")
        || family.starts_with("gemini-4-hydrogen")
        || family.starts_with("gemini-4-helium")
        || family.starts_with("gemini-helium")
}

/* Lowercased last path segment: the identity used for card inventory keys and
version comparisons, so ZHIPU/GLM-5.4 and glm-5.4 are the same model. */
pub(crate) fn model_basename(model: &str) -> String {
    model
        .trim()
        .to_ascii_lowercase()
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string()
}

pub(crate) fn configured_model_card(params: &Json) -> Option<Json> {
    params
        .get("model_card")
        .cloned()
        .filter(|card| card.as_object().is_some())
}

/* Cards learned by the model-intelligence pass, cached process-wide so the
inference hot path can consult them without touching SQLite. Same pattern
as the capability cache in capability_limits.rs. */
pub(crate) fn card_inventory() -> &'static RwLock<HashMap<String, Json>> {
    static INVENTORY: OnceLock<RwLock<HashMap<String, Json>>> = OnceLock::new();
    INVENTORY.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(crate) fn inventory_card(model: &str) -> Option<Json> {
    let key = model_basename(model);
    card_inventory()
        .read()
        .expect("card inventory lock")
        .get(&key)
        .cloned()
}

pub(crate) fn remember_inventory_card(key: &str, card: Json) {
    card_inventory()
        .write()
        .expect("card inventory lock")
        .insert(model_basename(key), card);
}

pub(crate) fn card_inventory_keys() -> Vec<String> {
    card_inventory()
        .read()
        .expect("card inventory lock")
        .keys()
        .cloned()
        .collect()
}

pub(crate) fn load_card_inventory(database: &Database) {
    let Ok(rows) = database.load_model_card_rows() else {
        return;
    };
    let mut inventory = card_inventory().write().expect("card inventory lock");
    for (key, card) in rows {
        if let Ok(card) = Json::parse(card.as_bytes()) {
            inventory.insert(key, card);
        }
    }
}
