//! Bounded, process-local input observations. These are heuristics, not proof
//! of which content the upstream read; persistence needs separate validation.

use super::*;

const MAX_ENTRIES: usize = 4096;
const TRUNCATION_RATIO_PERCENT: u64 = 60;

fn cache() -> &'static Mutex<HashMap<RouteKey, u64>> {
    static CACHE: OnceLock<Mutex<HashMap<RouteKey, u64>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Compare supported prepared text estimates with explicit total input usage.
/// Tokenization and wire overhead vary; cache-only usage, multimedia and
/// original pre-diet sizes are not valid observations. Callers exclude them.
/// Usage can arrive after stream commitment, so this affects only later turns.
pub(crate) fn note_observed_input(key: &RouteKey, sent_estimate: u64, reported: u64) {
    if reported == 0 || sent_estimate == 0 {
        return;
    }
    if u128::from(reported) * 100
        >= u128::from(sent_estimate) * u128::from(TRUNCATION_RATIO_PERCENT)
    {
        return;
    }
    let mut values = cache().lock().expect("observed input lock");
    if let Some(previous) = values.get_mut(key) {
        *previous = reported.max(*previous);
    } else {
        if values.len() >= MAX_ENTRIES {
            // No durable source exists: eviction forgets heuristic evidence,
            // like restart. Never claim this is persistent input protection.
            if let Some(evicted) = values.keys().next().cloned() {
                values.remove(&evicted);
            }
        }
        values.insert(key.clone(), reported);
    }
    eprintln!(
        "observed input ceiling: route={}/{} sent_estimate={sent_estimate} reported={reported}",
        key.0, key.1
    );
}

pub(crate) fn observed_input_ceiling(key: &RouteKey) -> Option<u64> {
    cache()
        .lock()
        .expect("observed input lock")
        .get(key)
        .copied()
}
