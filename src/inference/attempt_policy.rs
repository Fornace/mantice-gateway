//! A frozen request-wide ceiling that queue insertions cannot increase.
use super::*;

pub(super) struct AttemptPolicy {
    limit: usize,
    spent: usize,
}

impl AttemptPolicy {
    pub(super) fn new(initial_candidates: usize) -> Self {
        // Existing capability repair permits the initial attempt plus two repairs.
        // The idempotent context diet can add one further retry for the body.
        // Four slots per original candidate preserve both existing repair paths.
        Self {
            limit: initial_candidates.saturating_mul(4),
            spent: 0,
        }
    }

    pub(super) fn constrain_request(&mut self, body: Option<&Json>) -> Result<(), HttpResponse> {
        if let Some(limit) = body.and_then(|value| value.get("max_upstream_attempts")) {
            let limit = limit
                .as_u64()
                .filter(|value| (1..=3).contains(value))
                .ok_or_else(|| {
                    HttpResponse::error(400, "max_upstream_attempts must be from 1 to 3")
                })?;
            self.limit = self.limit.min(limit as usize);
        }
        Ok(())
    }

    pub(super) fn next(
        &mut self,
        state: &AppState,
        candidates: &[Candidate],
        index: &mut usize,
        trace: &Trace<'_>,
        last_error: &mut String,
    ) -> Option<(Candidate, u64)> {
        while *index < candidates.len() {
            if self.spent >= self.limit {
                *last_error = format!("request attempt limit exhausted ({})", self.limit);
                eprintln!("{last_error}");
                return None;
            }
            let candidate = candidates[*index].clone();
            *index += 1;
            self.spent += 1;
            let attempt = self.spent as u64;
            if candidate_enabled(
                &state.routing.read().expect("routing lock"),
                &candidate,
                trace.requested_model(),
            ) {
                return Some((candidate, attempt));
            }
            *last_error = "candidate disabled or removed since route selection".to_string();
            trace.skipped(
                &candidate,
                &candidate.deployment.config.upstream_model,
                attempt,
                "route_disabled",
            );
        }
        None
    }

    pub(super) fn has_capacity(&self) -> bool {
        self.spent < self.limit
    }
}
