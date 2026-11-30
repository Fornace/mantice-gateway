//! Process-local hard call/concurrency bounds; estimates are not billing claims.
use super::*;
use std::sync::{Mutex, OnceLock};

struct State {
    window: Instant,
    calls: u32,
    reserved_cost: f64,
    inflight: bool,
    cache: HashMap<String, (Instant, Class)>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            window: Instant::now(),
            calls: 0,
            reserved_cost: 0.0,
            inflight: false,
            cache: HashMap::new(),
        })
    })
}

pub(super) fn lookup(key: &str) -> Option<Class> {
    let mut state = state().lock().ok()?;
    state.cache.retain(|_, (created, class)| {
        created.elapsed() < Duration::from_secs(if *class == Class::Unknown { 60 } else { 3_600 })
    });
    state.cache.get(key).map(|(_, class)| *class)
}

pub(super) fn remember(key: String, class: Class) {
    if let Ok(mut state) = state().lock() {
        if state.cache.len() >= 256 {
            let oldest = state
                .cache
                .iter()
                .min_by_key(|(_, (created, _))| created)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                state.cache.remove(&oldest);
            }
        }
        state.cache.insert(key, (Instant::now(), class));
    }
}

pub(super) struct Permit;

pub(super) fn acquire(estimated_cost: f64) -> Option<Permit> {
    if !estimated_cost.is_finite() || !(0.0..=0.005).contains(&estimated_cost) {
        return None;
    }
    let mut state = state().lock().ok()?;
    if state.inflight {
        return None;
    }
    if state.window.elapsed() >= Duration::from_secs(3_600) {
        state.window = Instant::now();
        state.calls = 0;
        state.reserved_cost = 0.0;
    }
    if state.calls >= 60 || state.reserved_cost + estimated_cost > 0.25 {
        return None;
    }
    state.inflight = true;
    state.calls += 1;
    state.reserved_cost += estimated_cost;
    Some(Permit)
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Ok(mut state) = state().lock() {
            state.inflight = false;
        }
    }
}
