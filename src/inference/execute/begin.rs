//! Claim one route circuit and record the attempt before upstream I/O.
use super::*;

pub(super) struct BeginInput<'a> {
    pub(super) state: &'a AppState,
    pub(super) candidate: &'a Candidate,
    pub(super) model: &'a str,
    pub(super) attempt: u64,
    pub(super) last_error: &'a mut String,
    pub(super) quarantined_routes: &'a mut u64,
    pub(super) attempted_routes: &'a mut u64,
    pub(super) best_input_limit: &'a mut Option<u64>,
    pub(super) trace: &'a Trace<'a>,
}

pub(super) fn claim(input: BeginInput<'_>) -> Option<(RouteKey, u64)> {
    let route_key = candidate_route_key(input.candidate, input.model);
    let Some(generation) = try_begin_route_attempt(input.state, &route_key) else {
        *input.last_error = format!("route {}/{} is quarantined", route_key.0, route_key.1);
        *input.quarantined_routes += 1;
        note_quarantined(
            input.state,
            input.trace,
            input.candidate,
            input.model,
            &route_key,
        );
        input.trace.skipped(
            input.candidate,
            input.model,
            input.attempt,
            "route_quarantined",
        );
        return None;
    };
    note_route_attempt(
        input.state,
        input.candidate,
        input.model,
        input.attempt,
        *input.attempted_routes == 0,
        input.best_input_limit,
        input.trace,
    );
    *input.attempted_routes += 1;
    Some((route_key, generation))
}
