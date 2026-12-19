//! Request intake: parse and validate the client request, then build the route plan.
//!
//! Everything here runs once, before the first upstream attempt. The `Err` arm carries
//! the response to return directly — a malformed body, a model the token may not use,
//! or no healthy route at all.

use super::*;
use crate::live_events::trace::Trace;
use std::time::Instant;

/// Intake owns parsed JSON, affinity, provenance and token estimates now.
/// Keep raw bytes only for multipart candidate preparation; JSON retries use
/// the owned body, not a second full upload retained until completion.
pub(super) fn retained_upload(request: HttpRequest, parsed_json: bool) -> Vec<u8> {
    let multipart = request.headers.get("content-type").is_some_and(|value| {
        value
            .to_ascii_lowercase()
            .starts_with("multipart/form-data")
    });
    if parsed_json && !multipart {
        Vec::new()
    } else {
        request.body
    }
}

pub(super) struct Intake<'a> {
    pub(super) shape: ClientShape,
    pub(super) client_shape: ClientShape,
    pub(super) body: Option<Json>,
    /// Original Anthropic body, kept beside the converted OpenAI body for
    /// native passthrough on anthropic-kind routes. Conversion, affinity and
    /// validation all still run on the converted body.
    pub(super) native_body: Option<Json>,
    /// Client anthropic-beta header value, forwarded (merged with the
    /// credential's own beta) on native anthropic upstream requests.
    pub(super) client_anthropic_beta: Option<String>,
    pub(super) multipart_content_type: Option<Result<String, String>>,
    pub(super) systemone_headers: Vec<(String, String)>,
    pub(super) requested_model: String,
    pub(super) stream_requested: bool,
    pub(super) input_tokens: u64,
    pub(super) session_key: Option<String>,
    pub(super) signature_scope: Option<String>,
    pub(super) candidates: Vec<Candidate>,
    pub(super) route_facts: RoutePlanFacts,
    pub(super) trace: Trace<'a>,
    pub(super) recovery: session_recovery::Recovery,
    pub(super) gateway_task_id: Option<String>,
}

pub(super) fn intake<'a>(
    state: &'a Arc<AppState>,
    request: &HttpRequest,
    path: &str,
    token_hash: Option<&str>,
    started: Instant,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
) -> Result<Intake<'a>, HttpResponse> {
    let shape = helpers::client_shape(path).unwrap_or(ClientShape::OpenAiChat);
    let multipart = shape == ClientShape::AudioTranscription
        || (matches!(shape, ClientShape::ImageEdit | ClientShape::SystemOne)
            && request.headers.get("content-type").is_some_and(|value| {
                value
                    .to_ascii_lowercase()
                    .starts_with("multipart/form-data")
            }));
    let multipart_content_type = multipart.then(|| {
        request
            .headers
            .get("content-type")
            .cloned()
            .ok_or_else(|| "multipart content type is required".to_string())
    });
    let systemone_headers = if shape == ClientShape::SystemOne {
        systemone::client_headers(request).map_err(|error| HttpResponse::error(400, error))?
    } else {
        Vec::new()
    };
    let body = if shape == ClientShape::SystemOne {
        Some(systemone::parse_request(request).map_err(|error| HttpResponse::error(400, error))?)
    } else if multipart {
        // Multipart bodies stay raw here: the model is read from the raw
        // upload below, and the fal JSON translation happens per candidate in
        // prepare::for_candidate once the provider kind is known.
        None
    } else {
        match Json::parse(&request.body) {
            Ok(mut body) => {
                if shape == ClientShape::ImageEdit {
                    normalize_image_references(&mut body)
                        .map_err(|error| HttpResponse::error(400, error))?;
                }
                Some(body)
            }
            Err(error) => {
                return Err(HttpResponse::error(400, format!("invalid JSON: {error}")));
            }
        }
    };
    let requested_model =
        match helpers::requested_model(shape, request, body.as_ref(), &multipart_content_type) {
            Ok(model) => model,
            Err(error) => return Err(HttpResponse::error(400, error)),
        };
    if let Some(token_hash) = token_hash
        && !token_allows_model(state, token_hash, &requested_model)
    {
        return Err(HttpResponse::error(
            403,
            format!("model {requested_model} is not allowed"),
        ));
    }
    let scope = session_scope::SessionScope::assess(request, token_hash, &requested_model);
    let scope_unavailable = scope.as_ref().err().copied();
    let scope = scope.ok();
    let signature_scope = scope.as_ref().map(|scope| scope.as_str().to_string());
    let recovery = session_recovery::Recovery::new(state, scope.clone()).map_err(|error| {
        HttpResponse::error(503, format!("session routing unavailable: {error}"))
    })?;
    let trace = Trace::start(
        &state.live_events,
        &requested_model,
        path,
        request.headers.get("x-request-id").map(String::as_str),
        scope,
    );
    if let Some(reason) = scope_unavailable {
        trace.scope_unavailable(reason);
    }
    if body
        .as_ref()
        .is_some_and(|body| body.get("allow_extra_credits").is_some())
    {
        trace.finish("invalid_request", 400, started.elapsed());
        return Err(HttpResponse::error(
            400,
            "allow_extra_credits is not a request option; manage account billing with the provider",
        ));
    }
    let stream_requested = body
        .as_ref()
        .and_then(|body| body.get("stream"))
        .and_then(Json::as_bool)
        .unwrap_or(false);
    // The pre-conversion Anthropic body is retained for native passthrough on
    // anthropic-kind routes; the client beta header travels with it.
    let native_body = (shape == ClientShape::Anthropic)
        .then(|| body.clone())
        .flatten();
    let client_anthropic_beta = (shape == ClientShape::Anthropic)
        .then(|| {
            request
                .headers
                .get("anthropic-beta")
                .map(|value| value.to_string())
        })
        .flatten();
    let (shape, mut body) = anthropic_openai::to_upstream_openai(shape, body).map_err(|error| {
        trace.finish("invalid_request", 400, started.elapsed());
        HttpResponse::error(400, error)
    })?;
    let client_shape = helpers::client_shape(path).expect("validated shape");
    let input_tokens = native_body
        .as_ref()
        .or(body.as_ref())
        .map(estimate_json_tokens)
        .unwrap_or_else(|| estimate_tokens(&request.body));
    let Some((session_key, plan)) = prepare::affinity_and_candidates(
        state,
        prepare::RoutingInput {
            request,
            body: body.as_ref(),
            token_hash,
            model: &requested_model,
            shape,
            stream_requested,
        },
        stream_sink,
    ) else {
        record_failure(
            state,
            "none",
            &requested_model,
            token_hash.map(str::to_string),
            499,
            started.elapsed(),
            input_tokens,
        );
        trace.finish("client_disconnected", 0, started.elapsed());
        return Err(HttpResponse {
            status: 0,
            content_type: String::new(),
            headers: Vec::new(),
            body: Vec::new(),
        });
    };
    let route_facts = plan.facts;
    let mut candidates = plan.candidates;
    if shape == ClientShape::SystemOne {
        let long_context = systemone_headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("TypeSafe-Danger-Zone-Long-Context"));
        for candidate in &mut candidates {
            candidate.input_limit =
                systemone::input_limit(&candidate.deployment.config.params, long_context).or(
                    if long_context {
                        None
                    } else {
                        candidate.input_limit
                    },
                );
        }
    }
    // Existing warm destinations lead the eligible plan after content ranking.
    // New sessions retain the configured priority and content order.
    rank_for_content(&mut candidates, body.as_ref());
    recovery.reorder(&mut candidates, &requested_model);
    let available_input_ceiling = candidates
        .iter()
        .filter_map(|candidate| candidate.input_limit)
        .max();
    let exact_images = body
        .as_ref()
        .is_some_and(routing::image_admission::required);
    if shape != ClientShape::SystemOne
        && !exact_images
        && let (Some(body), Some(ceiling)) = (body.as_mut(), available_input_ceiling)
        && let Some(report) = context_diet::fit_input(body, ceiling, 0)
    {
        eprintln!(
            "context diet: group={requested_model} reason=available_context_ceiling {}",
            report.header_value()
        );
    }
    for (index, candidate) in candidates.iter().enumerate() {
        let model = effective_upstream_model(&candidate.deployment.config, &requested_model);
        trace.plan(candidate, &model, index as u64 + 1, candidates.len());
    }
    if candidates.is_empty() {
        record_failure(
            state,
            "none",
            &requested_model,
            token_hash.map(str::to_string),
            if route_facts.known_group && route_facts.compatible_routes > 0 {
                503
            } else if route_facts.known_group
                && (route_facts.configuration_error_routes > 0
                    || route_facts.configured_routes == 0)
            {
                500
            } else if route_facts.known_group {
                400
            } else {
                404
            },
            started.elapsed(),
            input_tokens,
        );
        if !route_facts.known_group {
            trace.unknown_model(started.elapsed());
            return Err(model_not_found_error(&requested_model));
        }
        if route_facts.compatible_routes == 0
            && (route_facts.configuration_error_routes > 0 || route_facts.configured_routes == 0)
        {
            trace.route_configuration_error(started.elapsed());
            return Err(route_configuration_error(
                &requested_model,
                route_facts.configured_routes,
                route_facts.configuration_error_routes,
            ));
        }
        if route_facts.compatible_routes == 0 {
            trace.no_compatible_route(started.elapsed());
            return Err(no_compatible_route_error(
                &requested_model,
                route_facts.configured_routes,
                route_facts.incompatible_routes,
                route_facts.mismatches,
            ));
        }
        trace.no_healthy_route(started.elapsed());
        return Err(no_route_available_error(&requested_model, &route_facts));
    }
    // Allocate before any upstream call: entropy failure must not strand paid work.
    let gateway_task_id = matches!(shape, ClientShape::VideoGeneration | ClientShape::MediaTask)
        .then(secure_random::secret)
        .transpose()
        .map_err(|_| {
            trace.finish("task_identity_unavailable", 503, started.elapsed());
            HttpResponse::error(503, "task identity unavailable; no task was submitted")
        })?;
    Ok(Intake {
        shape,
        client_shape,
        body,
        native_body,
        client_anthropic_beta,
        multipart_content_type,
        systemone_headers,
        requested_model,
        stream_requested,
        input_tokens,
        signature_scope: resolve_signature_scope(signature_scope, token_hash),
        session_key,
        candidates,
        route_facts,
        trace,
        recovery,
        gateway_task_id,
    })
}

/// Scope for Gemini thought-signature persistence (`gemini_signatures`).
/// Prefer the explicit per-conversation `SessionScope` header; otherwise fall
/// back to the bare token hash, never to the content-anchored cache-affinity
/// `session_key` (`sticky_routing::conversation_anchor`, hashed over the
/// system prompt + first user message). That anchor rotates whenever a
/// client compacts or prunes early history, which would silently orphan
/// signatures already persisted under the old scope and turn an ordinary
/// compaction into a permanent 503 mid-conversation. The token hash is
/// already a validated 64-hex digest and stable for the credential's whole
/// lifetime, so it satisfies `gemini_signatures::storage`'s scope format and
/// keeps signature persistence principal-scoped: an anonymous caller with no
/// token still gets no persistence, matching `SessionScope`'s own design.
fn resolve_signature_scope(
    session_scope: Option<String>,
    token_hash: Option<&str>,
) -> Option<String> {
    session_scope.or_else(|| token_hash.map(str::to_string))
}

#[cfg(test)]
mod resolve_signature_scope_tests {
    use super::resolve_signature_scope;

    #[test]
    fn explicit_session_scope_wins_over_token() {
        let session_scope = Some("a".repeat(64));
        assert_eq!(
            resolve_signature_scope(session_scope.clone(), Some("token-hash")),
            session_scope
        );
    }

    #[test]
    fn falls_back_to_the_bare_token_hash() {
        assert_eq!(
            resolve_signature_scope(None, Some("token-hash")),
            Some("token-hash".to_string())
        );
    }

    #[test]
    fn stays_none_for_an_unattributed_caller() {
        assert_eq!(resolve_signature_scope(None, None), None);
    }

    #[test]
    fn token_fallback_is_stable_across_changing_conversation_content() {
        // Simulates a client compacting/pruning history mid-conversation:
        // the content-anchored session_key would rotate, but resolving
        // straight from the token must not.
        let before = resolve_signature_scope(None, Some("token-hash"));
        let after_compaction = resolve_signature_scope(None, Some("token-hash"));
        assert_eq!(before, after_compaction);
    }
}
