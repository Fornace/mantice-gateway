//! Re-select transient failures through the existing route backoff and attempt budget.
//! Selection carries same-tier grace (R3b): when the preferred tier's
//! RateLimited circuit cools within the shared routing-wait budget, the wait
//! happens inside `prepare::select_with_wait` and the reselect returns the
//! recovered preferred tier instead of a deeper fallback.
use super::*;

pub(super) struct RetryInput<'a, 's> {
    pub(super) retryable_failures: bool,
    pub(super) state: &'a AppState,
    pub(super) session_key: Option<&'a str>,
    pub(super) requested_model: &'a str,
    pub(super) shape: ClientShape,
    pub(super) stream_requested: bool,
    pub(super) body: Option<&'a Json>,
    pub(super) recovery: &'a mut session_recovery::Recovery,
    pub(super) stream_sink: &'a mut Option<ClientStreamSink<'s>>,
    pub(super) started: Instant,
    pub(super) trace: &'a Trace<'a>,
    pub(super) attempted_routes: u64,
    pub(super) has_capacity: bool,
    pub(super) token_hash: Option<String>,
    pub(super) input_tokens: u64,
}

/// Uses the original wait and frozen attempt budgets. A committed stream is
/// never replayed; transient HTTP/transport failures can revisit a singleton
/// deployment only after its existing route circuit backoff permits it.
pub(super) fn select(input: RetryInput<'_, '_>) -> Result<Option<CandidatePlan>, HttpResponse> {
    if !input.retryable_failures
        || input.attempted_routes == 0
        || !input.has_capacity
        || input.started.elapsed().as_secs() >= input.state.route_wait_budget
    {
        return Ok(None);
    }
    let mut plan = match prepare::select_with_wait(
        input.state,
        input.session_key,
        input.requested_model,
        input.shape,
        input.stream_requested,
        input.body,
        input.stream_sink,
        input.started,
    ) {
        Some(plan) => plan,
        None => {
            record_failure(
                input.state,
                "none",
                input.requested_model,
                input.token_hash,
                499,
                input.started.elapsed(),
                input.input_tokens,
            );
            input
                .trace
                .finish("client_disconnected", 0, input.started.elapsed());
            return Err(HttpResponse {
                status: 0,
                content_type: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
            });
        }
    };
    if !plan.candidates.is_empty() {
        rank_for_content(&mut plan.candidates, input.body);
        input
            .recovery
            .reorder(&mut plan.candidates, input.requested_model);
        note_plan(input.trace, &plan.candidates, input.requested_model);
    }
    Ok(Some(plan))
}

pub(super) fn note_plan(trace: &Trace<'_>, candidates: &[Candidate], requested_model: &str) {
    for (index, candidate) in candidates.iter().enumerate() {
        let model = effective_upstream_model(&candidate.deployment.config, requested_model);
        trace.plan(candidate, &model, index as u64 + 1, candidates.len());
    }
}

/// The tier identity used by R3b/R3c scoping: (failover depth, priority).
pub(super) fn tier_of(candidate: &Candidate) -> (u64, u64) {
    (
        candidate.failover_depth,
        candidate.deployment.config.priority,
    )
}

/// R3b boundary probe: the attempt loop is about to descend below
/// `preferred` (the tier it last worked on). Is a route this request actually
/// attempted cooling with a RateLimited circuit that recovers within the
/// request-wide routing-wait allowance (debited from request start, never
/// reset per loop)? Honors the circuit's own open_until, so no early retries;
/// quota-dead and hard-failed routes never qualify. Pure circuit read: the
/// reselect that follows the boundary break owns the grace wait and adoption.
pub(super) fn tier_grace_available(
    state: &AppState,
    trace: &Trace<'_>,
    started: Instant,
    preferred: (u64, u64),
    descent: &Candidate,
) -> bool {
    if tier_of(descent) <= preferred {
        return false;
    }
    let now = unix_seconds();
    let remaining = state
        .route_wait_budget
        .saturating_sub(started.elapsed().as_secs());
    if remaining == 0 {
        return false;
    }
    let circuits = state.route_circuits.lock().expect("route circuits lock");
    trace.attempts().iter().any(|attempt| {
        circuits
            .get(&(attempt.provider_id.clone(), attempt.upstream_model.clone()))
            .is_some_and(|circuit| {
                circuit.failure_class == RouteFailureClass::RateLimited
                    && circuit.open_until > now
                    && circuit.open_until - now <= remaining
            })
    })
}
