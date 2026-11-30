//! Descriptions keyed by the content itself.
//!
//! This is what makes a bridged session affordable rather than merely possible.
//! An agent resends its whole transcript every turn, so one screenshot pasted
//! at turn 3 would otherwise be described again on turns 4, 5, 6 and every turn
//! after. Keyed by content hash, it is described once.
use super::*;
use std::sync::{Mutex, OnceLock};

const MAX_ENTRIES: usize = 512;
const TTL: Duration = Duration::from_secs(24 * 3_600);

/// Describer model and its description: a cached hit must be able to attribute
/// itself, or the marker would credit whichever model happened to run last.
type Entry = (Instant, String, String);

fn store() -> &'static Mutex<HashMap<String, Entry>> {
    static STORE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Identity of a part is its own bytes plus the modality, never the position in
/// the transcript: the same screenshot in a different turn is the same content.
pub(super) fn key(modality: Modality, payload: &str) -> String {
    format!("{}:{}", modality.label(), sha256_hex(payload.as_bytes()))
}

pub(super) fn lookup(key: &str) -> Option<(String, String)> {
    let mut store = store().lock().ok()?;
    store.retain(|_, (created, _, _)| created.elapsed() < TTL);
    store
        .get(key)
        .map(|(_, model, text)| (model.clone(), text.clone()))
}

pub(super) fn remember(key: String, model: String, description: String) {
    let Ok(mut store) = store().lock() else {
        return;
    };
    if store.len() >= MAX_ENTRIES {
        let oldest = store
            .iter()
            .min_by_key(|(_, (created, _, _))| *created)
            .map(|(key, _)| key.clone());
        if let Some(oldest) = oldest {
            store.remove(&oldest);
        }
    }
    store.insert(key, (Instant::now(), model, description));
}
