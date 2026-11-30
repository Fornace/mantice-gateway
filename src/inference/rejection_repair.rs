//! Bounded repairs of rejected requests, before any successful delivery.
use super::*;

pub(super) enum Recovery {
    Retry,
    Context,
    ContentPolicy,
    /// Carries the kinds this route refused, so exhaustion can name them and
    /// look for somewhere that reads them.
    Modality(BTreeSet<Modality>),
}

pub(super) struct Rejection<'a, 's> {
    pub state: &'a AppState,
    pub candidate: &'a Candidate,
    pub route_key: &'a RouteKey,
    pub model: &'a str,
    pub attempt: u64,
    pub latency: u64,
    pub response: &'a CurlResponse,
    pub trace: &'a Trace<'s>,
}

impl Rejection<'_, '_> {
    pub(super) fn recover(
        &self,
        candidates: &mut Vec<Candidate>,
        index: usize,
        body: &mut Option<Json>,
    ) -> Option<Recovery> {
        let response = self.response;
        if unreadable_error_envelope(&response.body) {
            // A partial/oversized error envelope is insufficient evidence to
            // alter input or route around an unreadable rejection.
            return None;
        }
        // Error-envelope semantics precede HTTP status. A recognized refusal is
        // local to this provider: record it, then let the candidate loop try the
        // next independently safeguarded route. Exhaustion preserves the refusal.
        if is_content_moderation_refusal(&response.body) {
            record_semantic_miss(
                self.state,
                self.candidate,
                self.route_key,
                self.model,
                self.attempt,
                self.latency,
                response,
                self.trace,
            );
            return Some(Recovery::ContentPolicy);
        }
        if response.status == 413 && !is_content_moderation_refusal(&response.body) {
            // A temporary byte cap with Retry-After is not permission to retry
            // this endpoint immediately. Leave ordinary fallback/response intact.
            if response.retry_after.is_some() {
                self.retain_other_endpoints(candidates, index);
                return None;
            }
            if !context_diet::shrink_for_retry(body, &self.candidate.group, self.model) {
                return None;
            }
            record_http_failure(
                self.candidate,
                self.model,
                self.attempt,
                self.latency,
                response,
                self.trace,
            );
            release_route_probe(self.state, self.route_key);
            candidates.insert(index, self.candidate.clone());
            return Some(Recovery::Retry);
        }
        if response.status != 400 && response.status != 413 {
            return None;
        }
        if response.status == 400
            && capability_repair::queue_if_mismatch(
                self.state,
                self.candidate,
                self.route_key,
                self.model,
                self.attempt,
                self.latency,
                response,
                self.trace,
                candidates,
                index,
                body.as_ref(),
            )
        {
            return Some(Recovery::Retry);
        }
        let miss = record_semantic_miss(
            self.state,
            self.candidate,
            self.route_key,
            self.model,
            self.attempt,
            self.latency,
            response,
            self.trace,
        )?;
        // The chain is out of routes and the last one refused the content. Ask a
        // model that can read it to describe it, then retry this same route with
        // text. Only here, and only once: while another candidate remains, a
        // route that natively reads the content is always the better answer than
        // a description of it.
        if miss == SemanticMiss::Modality
            && index >= candidates.len()
            && let Some(bridged) =
                modality_bridge::substitute(self.state, body, &self.candidate.group)
        {
            let notice = bridged.notice();
            eprintln!(
                "modality bridge: group={} model={} {notice}",
                self.candidate.group, self.model
            );
            self.trace
                .note(self.candidate, self.model, "modality_bridged", 0, &notice);
            modality_bridge::record_notice(self.trace.request_id(), notice);
            candidates.insert(index, self.candidate.clone());
            return Some(Recovery::Retry);
        }
        if matches!(miss, SemanticMiss::Context | SemanticMiss::Modality)
            && response.retry_after.is_none()
            && context_diet::shrink_for_retry(body, &self.candidate.group, self.model)
        {
            // A historical image/tool result can make an otherwise compatible
            // route reject the entire transcript. The diet preserves every
            // human turn and the latest two rounds, then retries this same
            // ordered route once before falling through to later providers.
            candidates.insert(index, self.candidate.clone());
        }
        Some(match miss {
            SemanticMiss::ContentPolicy => Recovery::ContentPolicy,
            SemanticMiss::Context => Recovery::Context,
            SemanticMiss::Modality => {
                Recovery::Modality(body.as_ref().map(request_modalities).unwrap_or_default())
            }
        })
    }

    fn retain_other_endpoints(&self, candidates: &mut Vec<Candidate>, index: usize) {
        let Ok(base) = resolved_provider_base_url(&provider_config(self.candidate)) else {
            return;
        };
        let mut position = index;
        while position < candidates.len() {
            let next = provider_config(&candidates[position]);
            if resolved_provider_base_url(&next).is_ok_and(|url| url == base) {
                self.trace.skipped(
                    &candidates[position],
                    &candidates[position].deployment.config.upstream_model,
                    position as u64 + 1,
                    "request_size_retry_after",
                );
                candidates.remove(position);
            } else {
                position += 1;
            }
        }
    }
}
