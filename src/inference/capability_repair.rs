use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn queue_if_mismatch(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    model: &str,
    attempt: u64,
    latency: u64,
    response: &CurlResponse,
    trace: &Trace<'_>,
    candidates: &mut Vec<Candidate>,
    index: usize,
    body: Option<&Json>,
) -> bool {
    let Some(limit) = record_capability_mismatch(
        state, candidate, route_key, model, attempt, latency, response, trace,
    ) else {
        return false;
    };
    queue_capability_repair(
        candidates,
        index,
        candidate,
        repair_output_limit(body, candidate),
        limit,
    );
    true
}
