//! Terminal outcomes for a request that ran out of candidate routes.
//!
//! Each semantic rejection the attempt loop counted has its own contract, so
//! exhaustion can name the cause the routes actually gave instead of whichever
//! provider happened to speak last.

use super::*;
use crate::live_events::trace::Trace;
use std::time::Instant;

/// Semantic rejections tallied across the attempt loop. Each one carries its
/// own terminal contract, so exhaustion can name the cause the routes actually
/// gave instead of whichever provider spoke last.
#[derive(Default)]
pub(crate) struct Misses {
    pub(crate) context: u64,
    pub(crate) content_policy: u64,
    pub(crate) modality: u64,
    pub(crate) modality_kinds: BTreeSet<Modality>,
    pub(crate) last_policy_error: String,
}

impl Misses {
    pub(crate) fn note_policy(&mut self, upstream_body: &[u8]) {
        self.last_policy_error = policy_error_body(upstream_body);
        self.content_policy += 1;
    }

    pub(crate) fn note_modality(&mut self, kinds: BTreeSet<Modality>) {
        self.modality += 1;
        self.modality_kinds.extend(kinds);
    }
}

/// Every candidate was skipped or failed. Distinguishes "every attempted
/// route rejected the input as too large" (400 size contract, so agent
/// clients compact and retry) from "every attempted route refused the
/// request's images" (400 modality contract) from "all routes quarantined"
/// (503, wait and retry) from "all providers failed" (502).
#[allow(clippy::too_many_arguments)]
pub(crate) fn routes_exhausted(
    state: &AppState,
    requested_model: &str,
    token_hash: Option<String>,
    input_tokens: u64,
    started: Instant,
    attempted_routes: u64,
    quarantined_routes: u64,
    preparation_failures: u64,
    misses: &Misses,
    best_input_limit: Option<u64>,
    route_facts: &RoutePlanFacts,
    last_error: &str,
    client_shape: ClientShape,
    client_stream_started: bool,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
    trace: &Trace<'_>,
) -> HttpResponse {
    // Context overflow is the diagnosis when every attempt missed on size, or when
    // the request positively exceeds the largest window that was eligible. The
    // second arm matters because one candidate that answers a 200 with an empty
    // completion instead of rejecting (rather than a real size rejection) used to
    // mask the diagnosis for the whole chain, and clients key their automatic
    // compaction on this code: losing it turns a recoverable overflow into a
    // dead session.
    let over_every_advertised_limit =
        misses.context > 0 && best_input_limit.is_some_and(|max| input_tokens > max);
    let all_attempts_context_missed = attempted_routes > 0 && misses.context == attempted_routes;
    // Every route that got as far as answering refused the content parts. The
    // group may still advertise image input -- the routes that can read images
    // were quarantined, or the operator put text-only routes in a mixed group.
    // Either way this request can never succeed as sent, so it is the client's
    // to fix, and a provider dialect would not tell it how.
    let all_attempts_modality_missed = attempted_routes > 0 && misses.modality == attempted_routes;
    let deferred_route_count = quarantined_routes.saturating_add(
        route_facts
            .excluded
            .iter()
            .filter(|route| route.stage == "quarantined")
            .count() as u64,
    );
    let deferred_routes = deferred_route_count > 0;
    let (status, response, terminal_message) = if misses.content_policy == 0
        && (all_attempts_context_missed || over_every_advertised_limit)
    {
        trace.finish("context_too_large", 400, started.elapsed());
        // The stream terminal cannot carry the JSON body, so it repeats the same
        // detector-anchored sentence the buffered body would have returned.
        let message = match best_input_limit {
            Some(max) => size_exceeded_message(input_tokens, max),
            None => size_exceeded_message_without_limit(input_tokens),
        };
        (
            400,
            context_length_exceeded_error(input_tokens, best_input_limit, Some(last_error)),
            message,
        )
    } else if attempted_routes == 0
        && !deferred_routes
        && preparation_failures > 0
        && matches!(
            client_shape,
            ClientShape::ImageGeneration | ClientShape::ImageEdit
        )
    {
        trace.finish("image_options_rejected", 400, started.elapsed());
        let message = format!("image request rejected before upstream submission: {last_error}");
        let mut response = HttpResponse::error(400, &message);
        response
            .headers
            .push(("x-should-retry".into(), "false".into()));
        (400, response, message)
    } else if misses.content_policy > 0 {
        trace.finish("content_policy_violation", 400, started.elapsed());
        (
            400,
            content_policy_violation_error(misses.last_policy_error.as_bytes()),
            content_policy_violation_message(misses.last_policy_error.as_bytes()),
        )
    } else if all_attempts_modality_missed {
        trace.finish("modality_not_supported", 400, started.elapsed());
        // Derived from the live registry, so the dead end carries its own way
        // out: an agent can re-issue against a named model without a human.
        let reachable = models_reading(
            state,
            token_hash.as_deref(),
            requested_model,
            &misses.modality_kinds,
        );
        let kinds = modality_labels(&misses.modality_kinds);
        (
            400,
            unsupported_modality_error(
                requested_model,
                attempted_routes,
                last_error,
                &kinds,
                &reachable,
            ),
            unsupported_modality_message(requested_model, &kinds, &reachable),
        )
    } else {
        let quarantined_only =
            attempted_routes == 0 && quarantined_routes > 0 && preparation_failures == 0;
        let message = if quarantined_only {
            format!("all routes quarantined for {requested_model}: {last_error}")
        } else if attempted_routes == 0 && deferred_routes {
            format!(
                "compatible routes temporarily unavailable for {requested_model}; other routes could not prepare the request"
            )
        } else {
            last_error.to_string()
        };
        let terminal_message = message.clone();
        if quarantined_only {
            trace.finish("all_routes_quarantined", 503, started.elapsed());
            let mut current_facts = route_facts.clone();
            current_facts.unavailable_routes = current_facts
                .unavailable_routes
                .saturating_add(quarantined_routes);
            (
                503,
                no_route_available_error(requested_model, &current_facts),
                terminal_message,
            )
        } else {
            // Attempted routes first, then the ones the plan never reached:
            // the client needs the whole chain, in the order it was considered.
            let mut reported = trace.attempts();
            let unreached = route_facts
                .excluded
                .iter()
                .filter(|route| !reported.contains(route))
                .cloned()
                .collect::<Vec<_>>();
            reported.extend(unreached);
            let response = upstream_failed_error(message, &reported, unix_seconds());
            let reason = if response.status == 400 {
                "all_providers_rejected_request"
            } else {
                "all_providers_failed"
            };
            trace.finish(reason, response.status, started.elapsed());
            (response.status, response, terminal_message)
        }
    };
    record_failure(
        state,
        "none",
        requested_model,
        token_hash,
        status,
        started.elapsed(),
        input_tokens,
    );
    let mut response = response;
    if attempted_routes == 0 && deferred_routes && preparation_failures > 0 {
        response
            .headers
            .push(("x-should-retry".into(), "true".into()));
    }
    if let Ok(Json::Object(mut body)) = Json::parse(&response.body)
        && let Some(Json::Object(error)) = body.get_mut("error")
        && let Some(Json::Object(details)) = error.get_mut("details")
    {
        // Trace retention is bounded; execution counters are the actual I/O count.
        details.insert("upstream_attempts".into(), Json::number(attempted_routes));
        details.insert(
            "quarantined_routes".into(),
            Json::number(deferred_route_count),
        );
        details.insert(
            "preparation_failures".into(),
            Json::number(preparation_failures),
        );
        response.body = Json::Object(body).encode().into_bytes();
    }
    if attempted_routes == 0 {
        metering::not_submitted(&mut response, trace.request_id());
    }
    // A stream that already sent bytes (even only heartbeats) cannot carry an
    // HTTP error anymore: end it with a visible terminal error instead of the
    // old silent empty-success terminal. It carries the same message the
    // buffered body would have, so a streaming client can classify the failure
    // exactly like a buffered one — passing the raw last upstream error here
    // instead stripped the context_length_exceeded anchor that clients match on.
    stream_or_response(
        client_stream_started,
        stream_sink,
        client_shape,
        requested_model,
        "error",
        &terminal_message,
        response,
    )
}
