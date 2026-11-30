//! Route-circuit lifecycle: opening and closing breakers, the single-flight
//! recovery probe, and picking a cooldown TTL from the upstream status.

use crate::*;

pub(crate) const MIN_ROUTE_FAILURE_TTL_SECONDS: u64 = 1_200;
// Transient statuses (429, 408, upstream 5xx and transport failures) back a
// route off briefly. ROUTE_THROTTLE_CACHE_SECONDS cannot exceed the hard-failure
// TTL. Request-scoped response deadlines never mutate a shared route circuit.
pub(crate) const DEFAULT_ROUTE_THROTTLE_TTL_SECONDS: u64 = 30;
// A failed connection uploaded no request. Its probe must fit inside the
// existing 30-second routing wait, not consume that allowance by itself.
const TRANSPORT_PROBE_SECONDS: u64 = 5;
pub(crate) fn candidate_route_key(candidate: &Candidate, upstream_model: &str) -> RouteKey {
    (
        candidate.deployment.config.provider_id.clone(),
        upstream_model.to_string(),
    )
}

pub(crate) fn claim_route_attempt(
    circuits: &mut HashMap<RouteKey, RouteCircuit>,
    key: &RouteKey,
    now: u64,
) -> bool {
    let Some(circuit) = circuits.get_mut(key) else {
        return true;
    };
    if circuit.open_until > now || circuit.probe_inflight {
        return false;
    }
    circuit.probe_inflight = true;
    true
}

pub(crate) fn try_begin_route_attempt(state: &AppState, key: &RouteKey) -> Option<u64> {
    let mut circuits = state.route_circuits.lock().expect("route circuits lock");
    let generation = circuits.get(key).map_or(0, |circuit| circuit.failures);
    claim_route_attempt(&mut circuits, key, unix_seconds()).then_some(generation)
}

pub fn route_failure_generation_is_current(
    circuits: &HashMap<RouteKey, RouteCircuit>,
    key: &RouteKey,
    observed_failures: u64,
) -> bool {
    circuits.get(key).map_or(0, |circuit| circuit.failures) == observed_failures
}

pub(crate) fn select_route_failure_ttl(
    class: RouteFailureClass,
    throttle_ttl: u64,
    failure_ttl: u64,
) -> u64 {
    match class {
        RouteFailureClass::Transport => throttle_ttl.min(TRANSPORT_PROBE_SECONDS),
        RouteFailureClass::RateLimited | RouteFailureClass::Upstream5xx => throttle_ttl,
        _ => failure_ttl,
    }
}

/// Apply the current transient cooldown to circuits loaded from an older process.
pub(crate) fn reconcile_loaded_circuit(circuit: &mut RouteCircuit, now: u64, throttle_ttl: u64) {
    if circuit.failure_class == RouteFailureClass::UpstreamOther {
        let failure = classify_route_failure(
            circuit.last_status,
            &circuit.last_error,
            None,
            circuit.updated_at,
        );
        circuit.failure_class = failure.class;
        circuit.recovery_at = circuit.recovery_at.or(failure.recovery_at);
    }
    if circuit.failure_class == RouteFailureClass::Upstream5xx {
        circuit.recovery_at = None;
    }
    if matches!(
        circuit.failure_class,
        RouteFailureClass::Transport | RouteFailureClass::Upstream5xx
    ) && circuit.open_until > now
    {
        let ttl = if circuit.failure_class == RouteFailureClass::Transport {
            throttle_ttl.min(TRANSPORT_PROBE_SECONDS)
        } else {
            throttle_ttl
        };
        circuit.open_until = circuit
            .open_until
            .min(circuit.updated_at.saturating_add(ttl));
    }
    if let Some(recovery_at) = circuit.recovery_at.filter(|recovery| *recovery > now) {
        circuit.open_until = recovery_at;
    }
}

pub fn open_route_circuit(
    state: &AppState,
    key: &RouteKey,
    observed_failures: u64,
    status: u16,
    error: &str,
    retry_after: Option<&str>,
    trigger: CircuitTrigger<'_>,
) {
    if request_scoped_upstream_deadline(status, error) {
        release_route_probe(state, key);
        return;
    }
    let circuit = {
        let mut circuits = state.route_circuits.lock().expect("route circuits lock");
        if !route_failure_generation_is_current(&circuits, key, observed_failures) {
            return;
        }
        let circuit = circuits.entry(key.clone()).or_default();
        let now = unix_seconds();
        let failure = classify_route_failure(status, error, retry_after, now);
        let ttl = select_route_failure_ttl(
            failure.class,
            state.route_throttle_ttl,
            state.route_failure_ttl,
        );
        circuit.open_until = failure
            .recovery_at
            .filter(|recovery| *recovery > now)
            .unwrap_or_else(|| now.saturating_add(ttl));
        circuit.updated_at = now;
        circuit.probe_inflight = false;
        circuit.failures = circuit.failures.saturating_add(1);
        circuit.last_status = status;
        circuit.last_error = error.chars().take(2_048).collect();
        circuit.failure_class = failure.class;
        circuit.recovery_at = failure.recovery_at;
        circuit.clone()
    };
    state.circuit_writer.enqueue(key, &circuit, status, trigger);
    emit_circuit_change(state);
}

pub fn clear_provider_circuits(state: &AppState, provider_id: &str) {
    let mut circuits = state.route_circuits.lock().expect("route circuits lock");
    let keys: Vec<RouteKey> = circuits
        .keys()
        .filter(|(p, _)| p == provider_id)
        .cloned()
        .collect();
    let mut cleared = Vec::new();
    for key in keys {
        if let Some(circuit) = circuits.remove(&key) {
            cleared.push((key, circuit));
        }
    }
    drop(circuits);
    for (key, circuit) in &cleared {
        state.circuit_writer.close(key, circuit);
    }
    if !cleared.is_empty() {
        emit_circuit_change(state);
    }
}

pub(crate) fn close_route_circuit(state: &AppState, key: &RouteKey) {
    let mut circuits = state.route_circuits.lock().expect("route circuits lock");
    if let Some(circuit) = close_recovery_probe(&mut circuits, key) {
        drop(circuits);
        state.circuit_writer.close(key, &circuit);
        emit_circuit_change(state);
    }
}

pub fn emit_circuit_change(state: &AppState) {
    state.live_events.emit(live_events::LiveEvent::request(
        "circuits_changed",
        "",
        "",
        "circuits_changed",
    ));
}

/// An older concurrent success must not erase a newer failure. A circuit only
/// closes when its one half-open recovery probe succeeds after the backoff.
pub(crate) fn close_recovery_probe(
    circuits: &mut HashMap<RouteKey, RouteCircuit>,
    key: &RouteKey,
) -> Option<RouteCircuit> {
    circuits
        .get(key)
        .is_some_and(|circuit| circuit.probe_inflight)
        .then(|| circuits.remove(key))
        .flatten()
}

pub(crate) fn release_route_probe(state: &AppState, key: &RouteKey) {
    if let Some(circuit) = state
        .route_circuits
        .lock()
        .expect("route circuits lock")
        .get_mut(key)
    {
        circuit.probe_inflight = false;
    }
}

/// The last upstream failure recorded for a route, so a plan that skipped the
/// route can still report *why* it was skipped instead of only that it was.
pub(crate) fn route_circuit_failure(state: &AppState, key: &RouteKey) -> Option<(u16, String)> {
    let circuits = state.route_circuits.lock().ok()?;
    circuits
        .get(key)
        .map(|circuit| (circuit.last_status, circuit.last_error.clone()))
}
