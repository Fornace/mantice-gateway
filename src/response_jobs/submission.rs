use super::*;

pub(crate) fn prepare(
    state: &AppState,
    principal: &ApiPrincipal,
    candidate: &Candidate,
    prepared: &mut PreparedRequest,
    model: &str,
    body: Option<&Json>,
    shape: ClientShape,
) -> Result<Option<Context>, PreparationError> {
    let Some(body) = body.filter(|_| shape == ClientShape::OpenAiResponses) else {
        return Ok(None);
    };
    let wire = Json::parse(&prepared.body)?;
    if wire.get("background").and_then(Json::as_bool) == Some(true)
        && body.get("background").and_then(Json::as_bool) != Some(true)
    {
        return Err("route introduced background mode without caller authorization".into());
    }
    let body = translate_previous(state, principal, candidate, prepared, model, body)?;
    if body.get("background").and_then(Json::as_bool) != Some(true) {
        return Ok(None);
    }
    Context::for_submission(state, principal, candidate, prepared, model, &body).map(Some)
}

fn translate_previous(
    state: &AppState,
    principal: &ApiPrincipal,
    candidate: &Candidate,
    prepared: &mut PreparedRequest,
    model: &str,
    body: &Json,
) -> Result<Json, PreparationError> {
    let mut original = body.clone();
    let Some(id) = body.get("previous_response_id").and_then(Json::as_str) else {
        return Ok(original);
    };
    if !id.starts_with("resp_mantice1_") && !submission_handle::is_handle(id) {
        return Ok(original);
    }
    let key = LocatorKey::load(&state.db).map_err(|_| PreparationError::Storage)?;
    let binding = if submission_handle::is_handle(id) {
        submission_handle::resolve(&state.db, &key, id, principal)
            .map_err(PreparationError::Reference)?
            .binding
    } else {
        let invalid =
            || PreparationError::Reference(HttpResponse::error(400, "previous response not found"));
        let binding = key.decode(id, principal).ok_or_else(invalid)?;
        if !identity::retained(&state.db, &binding, id).map_err(|_| PreparationError::Storage)? {
            return Err(invalid());
        }
        binding
    };
    if candidate.deployment.config.id != binding.deployment_id
        || candidate.deployment.config.provider_id != binding.provider_id
        || model != binding.upstream_model
    {
        return Err("continuation requires the original Responses destination and model".into());
    }
    let target = target::resolve(state, &binding)?;
    if !constant_time_eq(
        &target::fingerprint(prepared),
        &target::fingerprint(&target.prepared),
    ) {
        return Err("continuation transport differs from the original Responses account".into());
    }
    let mut wire = Json::parse(&prepared.body)?;
    if wire.get("previous_response_id") != body.get("previous_response_id") {
        return Err("route changed previous_response_id".into());
    }
    *wire
        .get_mut("previous_response_id")
        .ok_or("previous_response_id missing")? = Json::string(&binding.upstream_id);
    *original
        .get_mut("previous_response_id")
        .ok_or("previous_response_id missing")? = Json::string(&binding.upstream_id);
    prepared.body = wire.encode().into_bytes();
    Ok(original)
}

/// A known rejection may use normal capability/transient recovery. An accepted
/// or ambiguously accepted POST must never fall back to another generation.
pub(crate) fn settle(
    context: &Context,
    outcome: &inference_stream::Outcome,
) -> Option<HttpResponse> {
    use upstream_http::Error;
    context.finish_submission(outcome);
    if outcome.started {
        return Some(already_written());
    }
    match &outcome.response {
        Ok(response) if response.status == 400 && is_content_moderation_refusal(&response.body) => {
            Some(
                if response
                    .wire
                    .as_ref()
                    .is_some_and(|wire| (200..300).contains(&wire.status))
                {
                    // A successful SSE wire reply was already normalized; retain
                    // its original provider code rather than wrapping it twice.
                    HttpResponse::text(
                        response.status,
                        &response.content_type,
                        response.body.clone(),
                    )
                } else {
                    content_policy_violation_error(&response.body)
                },
            )
        }
        Ok(response) if (200..300).contains(&response.status) => {
            if let Some(error) = &outcome.upstream_failed {
                return Some(uncertain(context, error));
            }
            Some(HttpResponse::text(
                response.status,
                &response.content_type,
                response.body.clone(),
            ))
        }
        Ok(response)
            if response.status >= 500
                || response.status == 408
                || context.reference().is_some() =>
        {
            Some(uncertain(
                context,
                "background submission outcome is uncertain; do not resubmit",
            ))
        }
        Err(_)
            if context.reference().is_none() && submission_state::definitely_not_sent(outcome) =>
        {
            None
        }
        Err(Error::ClientWrite) => Some(already_written()),
        Err(_) => Some(if outcome.started {
            already_written()
        } else {
            uncertain(
                context,
                "background submission interrupted; do not resubmit",
            )
        }),
        _ => None,
    }
}

pub(super) fn already_written() -> HttpResponse {
    HttpResponse {
        status: 0,
        content_type: String::new(),
        headers: Vec::new(),
        body: Vec::new(),
    }
}

pub(super) fn uncertain(context: &Context, message: &str) -> HttpResponse {
    let reference = context.reference();
    let submission = context.submission_handle();
    let mut response = HttpResponse::json(
        409,
        object([(
            "error",
            object([
                ("type", Json::string("gateway_error")),
                ("code", Json::string("response_submission_uncertain")),
                ("message", Json::string(message)),
                ("retryable", Json::Bool(false)),
                (
                    "response_id",
                    reference
                        .as_ref()
                        .map(|r| Json::string(&r.locator))
                        .unwrap_or(Json::Null),
                ),
                (
                    "submission_id",
                    submission.as_ref().map(Json::string).unwrap_or(Json::Null),
                ),
                (
                    "recovery",
                    Json::string(if reference.is_some() {
                        "retrieve_response"
                    } else if submission.is_some() {
                        "retrieve_submission"
                    } else {
                        "provider_reconciliation_required"
                    }),
                ),
            ]),
        )]),
    );
    // The OpenAI SDK retries409 by default; JSON retryable:false is not read.
    // Creation must not be replayed while a provider may already own the job.
    response
        .headers
        .push(("x-should-retry".into(), "false".into()));
    response
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_settlement(
    state: &AppState,
    candidate: &Candidate,
    route_key: &RouteKey,
    model: &str,
    attempt: u64,
    latency: u64,
    started: Instant,
    trace: &live_events::trace::Trace<'_>,
    response: &HttpResponse,
) {
    finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
    finish_deployment_request(
        &candidate.deployment,
        RequestHealthOutcome::Neutral,
        latency,
    );
    release_route_probe(state, route_key);
    let reason = if response.status == 409 {
        "response_submission_uncertain"
    } else {
        "response_job_owned"
    };
    trace.attempt_finished(candidate, model, attempt, reason, response.status, latency);
    trace.finish_route(
        candidate,
        model,
        attempt,
        reason,
        response.status,
        started.elapsed(),
    );
}
