use std::time::Duration;

use crate::{AttemptOutcome, Candidate};

use super::{LiveEvent, LiveEventHub};

pub(crate) struct Trace<'a> {
    hub: &'a LiveEventHub,
    request_id: String,
    edge_request_id: Option<String>,
    session_scope: Option<crate::session_scope::SessionScope>,
    model: String,
    error_diagnostic_claimed: std::sync::atomic::AtomicBool,
    /// Bounded per-route failure ledger. The trace already witnesses every
    /// attempt, so the terminal 502 can explain the whole plan without
    /// threading a second collection through the attempt loop.
    attempts: std::sync::Mutex<Vec<AttemptOutcome>>,
}

impl<'a> Trace<'a> {
    pub(crate) fn start(
        hub: &'a LiveEventHub,
        model: &str,
        endpoint: &str,
        edge_request_id: Option<&str>,
        session_scope: Option<crate::session_scope::SessionScope>,
    ) -> Self {
        let trace = Self {
            hub,
            request_id: hub.request_id(),
            edge_request_id: edge_request_id.map(str::to_string),
            session_scope,
            model: model.to_string(),
            error_diagnostic_claimed: std::sync::atomic::AtomicBool::new(false),
            attempts: std::sync::Mutex::new(Vec::new()),
        };
        trace.hub.emit(
            trace
                .request_event("request_started", "accepted")
                .endpoint(endpoint)
                .edge_request_id(trace.edge_request_id.as_deref()),
        );
        trace
    }

    pub(crate) fn request_id(&self) -> &str {
        &self.request_id
    }

    pub(crate) fn requested_model(&self) -> &str {
        &self.model
    }

    /// At most one paid diagnostic attempt across this entire request's routes.
    pub(crate) fn claim_error_diagnostic(&self) -> bool {
        !self
            .error_diagnostic_claimed
            .swap(true, std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn error_classified(&self, class: &'static str) {
        self.hub.emit(self.request_event("error_classified", class));
    }

    pub(crate) fn scope_unavailable(&self, reason: &'static str) {
        self.hub.emit(
            self.request_event("session_scope_unavailable", reason)
                .edge_request_id(self.edge_request_id.as_deref()),
        );
    }

    pub(crate) fn plan(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        position: u64,
        candidate_count: usize,
    ) {
        self.hub.emit(
            self.route_event(
                "route_plan",
                candidate,
                upstream_model,
                position,
                "candidate_eligible",
            )
            .candidates(candidate_count),
        );
    }

    pub(crate) fn no_healthy_route(&self, latency: Duration) {
        self.hub.emit(
            self.request_event("route_plan", "no_healthy_route")
                .candidates(0),
        );
        self.finish("no_healthy_route", 503, latency);
    }

    pub(crate) fn no_compatible_route(&self, latency: Duration) {
        self.hub.emit(
            self.request_event("route_plan", "no_compatible_route")
                .candidates(0),
        );
        self.finish("no_compatible_route", 400, latency);
    }

    pub(crate) fn route_configuration_error(&self, latency: Duration) {
        self.hub.emit(
            self.request_event("route_plan", "route_configuration_error")
                .candidates(0),
        );
        self.finish("route_configuration_error", 500, latency);
    }

    pub(crate) fn unknown_model(&self, latency: Duration) {
        self.hub.emit(
            self.request_event("route_plan", "unknown_model")
                .candidates(0),
        );
        self.finish("unknown_model", 404, latency);
    }

    pub(crate) fn route(
        &self,
        kind: &'static str,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
        reason: &'static str,
        outcome: (u16, u64),
    ) {
        self.hub.emit(
            self.route_event(kind, candidate, upstream_model, attempt, reason)
                .outcome(outcome.0, outcome.1),
        );
    }

    pub(crate) fn skipped(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
        reason: &'static str,
    ) {
        self.route(
            "attempt_skipped",
            candidate,
            upstream_model,
            attempt,
            reason,
            (0, 0),
        );
    }

    pub(crate) fn failover(&self, candidate: &Candidate, upstream_model: &str, attempt: u64) {
        self.route(
            "failover",
            candidate,
            upstream_model,
            attempt,
            "previous_attempt_failed",
            (0, 0),
        );
    }

    pub(crate) fn attempt_started(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
    ) {
        self.route(
            "attempt_started",
            candidate,
            upstream_model,
            attempt,
            "upstream_attempt",
            (0, 0),
        );
    }

    pub(crate) fn attempt_finished(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
        reason: &'static str,
        status: u16,
        latency_micros: u64,
    ) {
        self.route(
            "attempt_finished",
            candidate,
            upstream_model,
            attempt,
            reason,
            (status, latency_micros / 1_000),
        );
    }

    pub(crate) fn transport_failed(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
        latency_micros: u64,
        code: i32,
        phase: crate::upstream_http::TransportPhase,
    ) {
        let mut event = self
            .route_event(
                "attempt_finished",
                candidate,
                upstream_model,
                attempt,
                super::transport_reason(code, phase),
            )
            .outcome(0, latency_micros / 1_000);
        event.transport_failure = crate::object([
            ("curl_code", crate::Json::number(code)),
            ("phase", crate::Json::string(phase.as_str())),
            (
                "status_scope",
                crate::Json::string("gateway_transport_failure"),
            ),
            ("upstream_http_status", crate::Json::Null),
        ]);
        self.hub.emit(event);
    }

    pub(crate) fn rejected(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
        reason: &'static str,
        latency_micros: u64,
        response: &crate::CurlResponse,
    ) {
        let event = self
            .route_event(
                "attempt_finished",
                candidate,
                upstream_model,
                attempt,
                reason,
            )
            .outcome(response.status, latency_micros / 1_000)
            .with_rejection_evidence(response);
        self.note_with_retry(
            candidate,
            upstream_model,
            "attempted",
            response.status,
            &String::from_utf8_lossy(&response.body),
            response.retry_after.as_deref(),
        );
        self.hub.emit(if reason == "content_policy_violation" {
            event.with_policy_evidence(&response.body)
        } else {
            event
        });
    }

    /// Record why one route did not answer. `stage` is `attempted`,
    /// `preparation_failed` or `quarantined`.
    pub(crate) fn note(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        stage: &'static str,
        status: u16,
        error: &str,
    ) {
        self.note_with_retry(candidate, upstream_model, stage, status, error, None);
    }

    fn note_with_retry(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        stage: &'static str,
        status: u16,
        error: &str,
        retry_after: Option<&str>,
    ) {
        // Enough to explain an exhausted plan; never a log sink.
        const MAX_ROUTES: usize = 16;
        const MAX_ERROR_CHARS: usize = 16 * 1024;
        let Ok(mut attempts) = self.attempts.lock() else {
            return;
        };
        if attempts.len() >= MAX_ROUTES {
            return;
        }
        attempts.push(AttemptOutcome {
            provider_id: candidate.deployment.config.provider_id.clone(),
            deployment_id: candidate.deployment.config.id.clone(),
            upstream_model: upstream_model.to_string(),
            stage,
            status,
            error: error.chars().take(MAX_ERROR_CHARS).collect(),
            retry_after: retry_after.map(str::to_string),
        });
    }

    pub(crate) fn attempts(&self) -> Vec<AttemptOutcome> {
        self.attempts
            .lock()
            .map(|attempts| attempts.clone())
            .unwrap_or_default()
    }

    pub(crate) fn finish(&self, reason: &'static str, status: u16, latency: Duration) {
        self.hub.emit(
            self.request_event("request_finished", reason)
                .edge_request_id(self.edge_request_id.as_deref())
                .outcome(status, latency.as_millis() as u64),
        );
    }

    pub(crate) fn finish_route(
        &self,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
        reason: &'static str,
        status: u16,
        latency: Duration,
    ) {
        self.hub.emit(
            self.route_event(
                "request_finished",
                candidate,
                upstream_model,
                attempt,
                reason,
            )
            .edge_request_id(self.edge_request_id.as_deref())
            .outcome(status, latency.as_millis() as u64),
        );
    }

    fn route_event(
        &self,
        kind: &'static str,
        candidate: &Candidate,
        upstream_model: &str,
        attempt: u64,
        reason: &'static str,
    ) -> LiveEvent {
        self.request_event(kind, reason)
            .edge_request_id(self.edge_request_id.as_deref())
            .route(
                &candidate.group,
                &candidate.deployment.config.provider_id,
                &candidate.deployment.config.id,
                upstream_model,
                attempt,
                candidate.failover_depth,
            )
    }

    fn request_event(&self, kind: &'static str, reason: &'static str) -> LiveEvent {
        let mut event = LiveEvent::request(kind, &self.request_id, &self.model, reason)
            .edge_request_id(self.edge_request_id.as_deref());
        event.session_scope = self
            .session_scope
            .as_ref()
            .map(|scope| scope.as_str().to_string())
            .unwrap_or_default();
        event
    }
}
