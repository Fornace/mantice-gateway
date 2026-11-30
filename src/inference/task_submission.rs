use super::*;

struct FailureEvidence {
    status: u16,
    transport_code: i64,
    reason: &'static str,
    retry_after: Option<String>,
}

fn failure_evidence(
    response: &Result<CurlResponse, upstream_http::Error>,
) -> Option<FailureEvidence> {
    match response {
        Ok(response)
            if shared_route_failure_status(response.status)
                && !is_content_moderation_refusal(&response.body)
                && !request_scoped_upstream_deadline(
                    response.status,
                    &String::from_utf8_lossy(&response.body),
                ) =>
        {
            Some(FailureEvidence {
                status: response.status,
                transport_code: 0,
                reason: live_events::status_reason(response.status),
                retry_after: response.retry_after.clone(),
            })
        }
        Err(upstream_http::Error::Transport { code, phase, .. })
            if phase.is_route_health_evidence() =>
        {
            Some(FailureEvidence {
                status: 0,
                transport_code: *code as i64,
                reason: live_events::transport_reason(*code, *phase),
                retry_after: None,
            })
        }
        _ => None,
    }
}

pub(super) struct Attempt<'a> {
    pub state: &'a AppState,
    pub trace: &'a Trace<'a>,
    pub requested_model: &'a str,
    pub token_hash: Option<&'a str>,
    pub input_tokens: u64,
    pub started: Instant,
}

impl Attempt<'_> {
    pub(super) fn run(
        &self,
        submission: &task_journal::Submission<'_>,
        candidate: &Candidate,
        route_generation: u64,
        model: &str,
        attempt: u64,
        request: impl FnOnce() -> inference_stream::Outcome,
    ) -> Result<inference_stream::Outcome, HttpResponse> {
        let begun = Instant::now();
        let route_key = candidate_route_key(candidate, model);
        let mut evidence = None;
        let provider_id = candidate
            .provider
            .config
            .read()
            .expect("provider config lock")
            .id
            .clone();
        let result = submission.begin(&provider_id).and_then(|()| {
            let outcome = request();
            evidence = failure_evidence(&outcome.response);
            submission.observe(&outcome.response)?;
            Ok(outcome)
        });
        if let Err(response) = &result {
            let latency = begun.elapsed().as_micros() as u64;
            let health = if evidence.is_some() {
                RequestHealthOutcome::Failure
            } else {
                RequestHealthOutcome::Neutral
            };
            finish_provider_request(&candidate.provider, health, latency);
            finish_deployment_request(&candidate.deployment, health, latency);
            if let Some(evidence) = &evidence {
                open_route_circuit(
                    self.state,
                    &route_key,
                    route_generation,
                    evidence.status,
                    "async task submission failed; acceptance remains uncertain",
                    evidence.retry_after.as_deref(),
                    route_failure_events::CircuitTrigger {
                        token_hash: self.token_hash,
                        request_id: self.trace.request_id(),
                        deployment_id: &candidate.deployment.config.id,
                        requested_model: self.requested_model,
                        attempt,
                        failover_depth: candidate.failover_depth,
                        transport_code: evidence.transport_code,
                        reason: evidence.reason,
                    },
                );
            } else {
                release_route_probe(self.state, &route_key);
            }
            let reason = if response.status == 409 {
                "task_reference_unavailable"
            } else {
                "task_persistence_unavailable"
            };
            self.trace.attempt_finished(
                candidate,
                model,
                attempt,
                evidence.as_ref().map_or(reason, |evidence| evidence.reason),
                evidence
                    .as_ref()
                    .map_or(response.status, |evidence| evidence.status),
                latency,
            );
            self.trace.finish_route(
                candidate,
                model,
                attempt,
                reason,
                response.status,
                self.started.elapsed(),
            );
            record_failure(
                self.state,
                &provider_id,
                self.requested_model,
                self.token_hash.map(str::to_owned),
                response.status,
                self.started.elapsed(),
                self.input_tokens,
            );
        }
        result
    }
}
