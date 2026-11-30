//! Settle local persistence/ownership failures before ordinary provider failover.
use super::*;

pub(super) struct Settlement<'a> {
    pub state: &'a AppState,
    pub candidate: &'a Candidate,
    pub route_key: &'a RouteKey,
    pub model: &'a str,
    pub attempt: u64,
    pub latency: u64,
    pub shape: ClientShape,
    pub started: Instant,
    pub trace: &'a Trace<'a>,
}

/// What `Settlement::send` produced for this one candidate attempt.
pub(super) enum Sent {
    /// A normal outcome, for execute::run's match to inspect as before.
    Outcome(Box<inference_stream::Outcome>),
    /// A retriable signature/storage hiccup, already recorded into the
    /// caller's `last_error`: execute::run should try the next candidate.
    Retry,
}

impl Settlement<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn send(
        &mut self,
        prepared: &PreparedRequest,
        config: &ProviderConfig,
        settings: inference_stream::Settings,
        stream_requested: bool,
        sink: &mut Option<ClientStreamSink<'_>>,
        job: Option<&response_jobs::Context>,
        last_error: &mut String,
        report: &mut dyn FnMut(&Settlement<'_>, &inference_stream::Outcome),
        video_submission: Option<&task_journal::Submission<'_>>,
    ) -> Result<Sent, HttpResponse> {
        // Serialize admission with registry publication, not with network I/O.
        // Requests admitted before a disable may finish; stale queued attempts may not start.
        let registry = self.state.routing.read().expect("routing lock");
        if deployment_retirement::interrupted() {
            release_route_probe(self.state, self.route_key);
            return Err(error_contract::deployment::response(Some(false)));
        }
        if !candidate_enabled(&registry, self.candidate, self.model) {
            *last_error = "candidate disabled or removed before submission".to_string();
            self.trace
                .skipped(self.candidate, self.model, self.attempt, "route_disabled");
            release_route_probe(self.state, self.route_key);
            return Ok(Sent::Retry);
        }
        prepare::begin_submission(self.state, self.route_key, job)?;
        if let Some(submission) = video_submission
            && let Err(response) = submission.begin(&config.id)
        {
            release_route_probe(self.state, self.route_key);
            return Err(response);
        }
        begin_provider_request(&self.candidate.provider);
        begin_deployment_request(&self.candidate.deployment);
        drop(registry);
        self.trace
            .attempt_started(self.candidate, self.model, self.attempt);
        let started = Instant::now();
        let shape = settings.shape;
        let outcome = inference_stream::request_with_ownership(
            self.state,
            prepared,
            self.model,
            config,
            stream_requested,
            settings,
            sink,
            job,
        );
        self.latency = started.elapsed().as_micros() as u64;
        report(self, &outcome);
        if let Some(submission) = video_submission
            && let Err(response) = submission.observe(&outcome.response)
        {
            finish_provider_request(
                &self.candidate.provider,
                RequestHealthOutcome::Neutral,
                self.latency,
            );
            finish_deployment_request(
                &self.candidate.deployment,
                RequestHealthOutcome::Neutral,
                self.latency,
            );
            release_route_probe(self.state, self.route_key);
            self.trace.finish_route(
                self.candidate,
                self.model,
                self.attempt,
                "task_reference_unavailable",
                response.status,
                self.started.elapsed(),
            );
            return Err(response);
        }
        if matches!(
            outcome.response,
            Err(upstream_http::Error::DeploymentInterrupted { .. })
        ) {
            if let Some(job) = job {
                job.finish_submission(&outcome);
            }
            return Err(self.interrupted(&outcome, sink, shape));
        }
        if let Some(error) = &outcome.signature_error {
            return match self.signature_failed(error, outcome.committed, sink, shape) {
                Some(response) => Err(response),
                None => {
                    *last_error = error.clone();
                    Ok(Sent::Retry)
                }
            };
        }
        if let Some(response) = self.check(job, &outcome) {
            return Err(response);
        }
        Ok(Sent::Outcome(Box::new(outcome)))
    }

    pub(super) fn interrupted(
        &self,
        outcome: &inference_stream::Outcome,
        sink: &mut Option<ClientStreamSink<'_>>,
        shape: ClientShape,
    ) -> HttpResponse {
        let upstream_started = match &outcome.response {
            Err(upstream_http::Error::DeploymentInterrupted { upstream_started }) => {
                *upstream_started
            }
            _ => None,
        };
        finish_provider_request(
            &self.candidate.provider,
            RequestHealthOutcome::Neutral,
            self.latency,
        );
        finish_deployment_request(
            &self.candidate.deployment,
            RequestHealthOutcome::Neutral,
            self.latency,
        );
        release_route_probe(self.state, self.route_key);
        self.trace.attempt_finished(
            self.candidate,
            self.model,
            self.attempt,
            error_contract::deployment::CODE,
            503,
            self.latency,
        );
        self.trace.finish_route(
            self.candidate,
            self.model,
            self.attempt,
            error_contract::deployment::CODE,
            503,
            self.started.elapsed(),
        );
        error_contract::deployment::deliver(
            outcome.started,
            sink,
            shape,
            self.model,
            upstream_started,
        )
    }

    fn check(
        &self,
        job: Option<&response_jobs::Context>,
        outcome: &inference_stream::Outcome,
    ) -> Option<HttpResponse> {
        let response = response_jobs::settle_submission(job?, outcome)?;
        response_jobs::record_settlement(
            self.state,
            self.candidate,
            self.route_key,
            self.model,
            self.attempt,
            self.latency,
            self.started,
            self.trace,
            &response,
        );
        Some(response)
    }

    /// A signature/storage hiccup on this one candidate must not dead-end a
    /// request that still has other routes to try — most observed cases are
    /// a single provider's streaming quirk (e.g. an unstable tool-call id
    /// across deltas), unrelated to whether a *different* candidate can
    /// serve the request cleanly. Return `None` whenever nothing has reached
    /// the client yet: `send` turns that into `Sent::Retry` so execute::run
    /// tries the next candidate, same as for any other per-attempt failure,
    /// falling back to its ordinary routes_exhausted answer once candidates
    /// really do run out. Only answer the client directly here once committed
    /// content reached them and a clean retry is no longer possible.
    fn signature_failed(
        &self,
        error: &str,
        committed: bool,
        sink: &mut Option<ClientStreamSink<'_>>,
        shape: ClientShape,
    ) -> Option<HttpResponse> {
        finish_provider_request(
            &self.candidate.provider,
            RequestHealthOutcome::Neutral,
            self.latency,
        );
        finish_deployment_request(
            &self.candidate.deployment,
            RequestHealthOutcome::Neutral,
            self.latency,
        );
        release_route_probe(self.state, self.route_key);
        self.trace.attempt_finished(
            self.candidate,
            self.model,
            self.attempt,
            gemini_signatures::ERROR_CODE,
            503,
            self.latency,
        );
        if !committed {
            return None;
        }
        self.trace.finish_route(
            self.candidate,
            self.model,
            self.attempt,
            gemini_signatures::ERROR_CODE,
            503,
            self.started.elapsed(),
        );
        let response = gemini_signatures::failure(error);
        Some(stream_or_response(
            true,
            sink,
            shape,
            self.model,
            gemini_signatures::ERROR_CODE,
            "Tool-call signature persistence failed; completion withheld. Repair storage before retrying.",
            response,
        ))
    }
}
