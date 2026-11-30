//! Process-local hard call/cost/concurrency bounds for bridge calls.
//!
//! A bridge call is a real model call the client did not ask for, on a request
//! that was already failing. It must never become the expensive part of an
//! outage: every bound here is a ceiling, not a target, and exceeding one means
//! the gateway declines to bridge and returns the honest refusal instead.
use super::*;
use std::sync::{Mutex, OnceLock};

/// Most a single description may be estimated to cost, in USD.
pub(super) const MAX_CALL_COST: f64 = 0.02;
const MAX_CALLS_PER_HOUR: u32 = 240;
const MAX_COST_PER_HOUR: f64 = 2.0;
const MAX_CONCURRENT: u32 = 4;

struct State {
    window: Instant,
    calls: u32,
    reserved_cost: f64,
    inflight: u32,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            window: Instant::now(),
            calls: 0,
            reserved_cost: 0.0,
            inflight: 0,
        })
    })
}

pub(super) struct Permit;

pub(super) fn acquire(estimated_cost: f64) -> Option<Permit> {
    if !estimated_cost.is_finite() || !(0.0..=MAX_CALL_COST).contains(&estimated_cost) {
        return None;
    }
    let mut state = state().lock().ok()?;
    if state.window.elapsed() >= Duration::from_secs(3_600) {
        state.window = Instant::now();
        state.calls = 0;
        state.reserved_cost = 0.0;
    }
    if state.inflight >= MAX_CONCURRENT
        || state.calls >= MAX_CALLS_PER_HOUR
        || state.reserved_cost + estimated_cost > MAX_COST_PER_HOUR
    {
        return None;
    }
    state.inflight += 1;
    state.calls += 1;
    state.reserved_cost += estimated_cost;
    Some(Permit)
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Ok(mut state) = state().lock() {
            state.inflight = state.inflight.saturating_sub(1);
        }
    }
}
