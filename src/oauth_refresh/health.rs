// Refresh health bookkeeping for oauth2_refresh providers: last outcome and
// consecutive failure count per provider, surfaced on /admin/providers.
use crate::*;

/// Refresh outcome bookkeeping for `/admin/providers`, so an operator (and the
/// federated front door) can see whether an account's tokens still rotate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RefreshHealth {
    pub(crate) last_refresh_at: u64,
    pub(crate) last_refresh_ok: bool,
    pub(crate) refresh_failures: u32,
}
static REFRESH_HEALTH: Mutex<Option<HashMap<String, RefreshHealth>>> = Mutex::new(None);

pub(crate) fn record_refresh(provider_id: &str, ok: bool) {
    let mut guard = REFRESH_HEALTH.lock().expect("refresh health lock");
    let map = guard.get_or_insert_with(HashMap::new);
    let entry = map.entry(provider_id.to_string()).or_insert(RefreshHealth {
        last_refresh_at: 0,
        last_refresh_ok: true,
        refresh_failures: 0,
    });
    entry.last_refresh_at = unix_seconds();
    entry.last_refresh_ok = ok;
    entry.refresh_failures = if ok {
        0
    } else {
        entry.refresh_failures.saturating_add(1)
    };
}
pub(crate) fn refresh_health(provider_id: &str) -> Option<RefreshHealth> {
    REFRESH_HEALTH
        .lock()
        .expect("refresh health lock")
        .as_ref()
        .and_then(|map| map.get(provider_id).copied())
}
