use super::*;

const MAX_ENTRIES: usize = 4096;

#[derive(Default)]
struct Cache {
    values: HashMap<RouteKey, Option<u64>>,
}

impl Cache {
    fn insert(&mut self, key: RouteKey, value: Option<u64>) {
        if !self.values.contains_key(&key) && self.values.len() >= MAX_ENTRIES {
            // SQLite is authoritative. Eviction costs a future read, not a
            // forgotten persisted limit; negative entries are bounded too.
            if let Some(evicted) = self.values.keys().next().cloned() {
                self.values.remove(&evicted);
            }
        }
        self.values.insert(key, value);
    }
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

pub(crate) fn route_output_limit(
    state: &AppState,
    key: &RouteKey,
    params: &Json,
    model: &str,
) -> Option<u64> {
    let configured = configured_output_limit(params, model);
    let mut cache = cache().lock().expect("capability cache lock");
    let learned = if let Some(limit) = cache.values.get(key) {
        *limit
    } else {
        let limit = state.db.load_capability_limit(key).ok().flatten();
        cache.insert(key.clone(), limit);
        limit
    };
    match (configured, learned) {
        (Some(configured), Some(learned)) => Some(configured.min(learned)),
        (Some(configured), None) => Some(configured),
        (None, learned) => learned,
    }
}

pub(crate) fn remember_route_output_limit(state: &AppState, key: &RouteKey, limit: u64) {
    if limit == 0 {
        return;
    }
    let mut cache = cache().lock().expect("capability cache lock");
    // A key missing after eviction may already have a smaller durable limit.
    let previous = cache
        .values
        .get(key)
        .copied()
        .unwrap_or_else(|| state.db.load_capability_limit(key).ok().flatten());
    let learned = previous.map_or(limit, |value| value.min(limit));
    cache.insert(key.clone(), Some(learned));
    if previous.is_none_or(|value| limit < value) {
        let _ = state.db.upsert_capability_limit(key, learned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_and_negative_cache_entries_remain_bounded() {
        let mut cache = Cache::default();
        for index in 0..MAX_ENTRIES * 3 {
            cache.insert(
                ("fixture".into(), index.to_string()),
                (index % 2 == 0).then_some(8192),
            );
            assert!(cache.values.len() <= MAX_ENTRIES);
        }
        let key = ("fixture".into(), "current".into());
        cache.insert(key.clone(), None);
        for limit in [8192, 4096, 2048] {
            cache.insert(key.clone(), Some(limit));
            assert_eq!(cache.values.len(), MAX_ENTRIES);
            assert_eq!(cache.values.get(&key), Some(&Some(limit)));
        }
    }
}
