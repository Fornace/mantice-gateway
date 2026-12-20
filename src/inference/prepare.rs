use super::*;
mod candidate_json;
pub(crate) use candidate_json::{prepare_candidate_request, prepare_json_request};
mod native;

pub(super) struct RoutingInput<'a> {
    pub(super) request: &'a HttpRequest,
    pub(super) body: Option<&'a Json>,
    pub(super) token_hash: Option<&'a str>,
    pub(super) model: &'a str,
    pub(super) shape: ClientShape,
    /// The client's own stream flag. For Anthropic clients the converted body
    /// always says false, so routing must hear the pre-conversion value.
    pub(super) stream_requested: bool,
}

pub(super) fn affinity_and_candidates(
    state: &AppState,
    input: RoutingInput<'_>,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
) -> Option<(Option<String>, CandidatePlan)> {
    let resolved_model = state
        .routing
        .read()
        .ok()
        .and_then(|r| r.aliases.get(input.model).cloned())
        .unwrap_or_else(|| input.model.to_string());
    let session_key =
        session_affinity_key(input.request, input.body, input.token_hash, &resolved_model);
    let stream_requested = input.stream_requested;
    let plan = select_with_wait(
        state,
        session_key.as_deref(),
        input.model,
        input.shape,
        stream_requested,
        input.body,
        stream_sink,
        Instant::now(),
    )?;
    Some((session_key, plan))
}

/// The same bounded selection wait applies before the first attempt and after
/// an unuploaded transport failure. Neither wait claims a provider attempt.
///
/// Same-tier grace (R3b): when every ready route sits below a tier whose
/// RateLimited circuit is cooling, and that circuit recovers within the
/// request-wide routing-wait allowance (debited from request start, shared
/// with every earlier wait and never reset per loop), selection waits for the
/// recovery and retries the preferred tier instead of descending. Quota-dead
/// routes never trigger this wait; they keep their own quota reset path.
#[allow(clippy::too_many_arguments)]
pub(super) fn select_with_wait(
    state: &AppState,
    session_key: Option<&str>,
    model: &str,
    shape: ClientShape,
    stream_requested: bool,
    body: Option<&Json>,
    stream_sink: &mut Option<ClientStreamSink<'_>>,
    started: Instant,
) -> Option<CandidatePlan> {
    loop {
        if deployment_retirement::interrupted() {
            return None;
        }
        if stream_sink.as_mut().is_some_and(|sink| !sink(0, "", &[])) {
            return None;
        }
        let mut plan = select_candidates(state, session_key, model, shape, stream_requested, body);
        batches::context::rank(&mut plan);
        if !plan.candidates.is_empty() {
            let remaining = state
                .route_wait_budget
                .saturating_sub(started.elapsed().as_secs());
            let grace = plan
                .best_tier()
                .and_then(|ready| plan.facts.tier_grace_wait(ready, remaining))
                .filter(|seconds| *seconds > 0);
            if let Some(wait) = grace
                && !wait_while_live(stream_sink, Duration::from_secs(wait))
            {
                return None;
            }
            if grace.is_some() {
                continue;
            }
            return Some(plan);
        }
        let remaining = state
            .route_wait_budget
            .saturating_sub(started.elapsed().as_secs());
        let Some(wait) = plan
            .facts
            .transient_wait_seconds(remaining)
            .filter(|seconds| *seconds > 0)
        else {
            return Some(plan);
        };
        if !wait_while_live(stream_sink, Duration::from_secs(wait)) {
            return None;
        }
    }
}

/// Sleep for `duration`, polling the existing non-writing liveness probe.
/// Never reserve a provider attempt for a client that has already reset.
/// No sink means an internal/background request: preserve its full wait.
/// Returns false when the client disconnected or the process is retiring.
fn wait_while_live(stream_sink: &mut Option<ClientStreamSink<'_>>, duration: Duration) -> bool {
    let waiting = Instant::now();
    while waiting.elapsed() < duration {
        if deployment_retirement::interrupted() {
            return false;
        }
        if stream_sink.as_mut().is_some_and(|sink| !sink(0, "", &[])) {
            return false;
        }
        let remaining = duration.saturating_sub(waiting.elapsed());
        thread::sleep(remaining.min(Duration::from_millis(250)));
    }
    true
}

#[derive(Clone, Copy)]
pub(super) struct CandidateRequest<'a> {
    pub(super) config: &'a ProviderConfig,
    pub(super) candidate: &'a Candidate,
    pub(super) shape: ClientShape,
    pub(super) model: &'a str,
    pub(super) body: Option<&'a Json>,
    /// Original Anthropic body for native passthrough on anthropic routes.
    pub(super) native: Option<&'a Json>,
    /// Client anthropic-beta header value, merged onto the upstream request.
    pub(super) client_anthropic_beta: Option<&'a str>,
    pub(super) chat_adapter: bool,
    pub(super) session_key: Option<&'a str>,
    pub(super) signature_scope: Option<&'a str>,
    pub(super) multipart_content_type: Option<&'a Result<String, String>>,
    pub(super) path: &'a str,
    pub(super) request_body: &'a [u8],
}

pub(super) fn with_job_ownership(
    state: &AppState,
    principal: &ApiPrincipal,
    input: CandidateRequest<'_>,
) -> Result<(PreparedRequest, Option<response_jobs::Context>), response_jobs::PreparationError> {
    let config = {
        let registry = state
            .routing
            .read()
            .map_err(|_| "routing lock".to_string())?;
        plugin::active_plugin()
            .selected_credential(&registry, input.config, &input.candidate.deployment.config)
            .transpose()?
    };
    let input = CandidateRequest {
        config: config.as_ref().unwrap_or(input.config),
        ..input
    };
    let mut replay = None;
    if gemini_signatures::is_gemini(input.config, input.model)
        && let Some(body) = input.body
    {
        let mut body = body.clone();
        gemini_signatures::inject_openai(&state.db, input.signature_scope, &mut body).map_err(
            |error| response_jobs::PreparationError::Reference(gemini_signatures::failure(&error)),
        )?;
        replay = Some(body);
    }
    let mut prepared = for_candidate(CandidateRequest {
        body: replay.as_ref().or(input.body),
        ..input
    })?;
    apply_deployment_headers(
        &input.candidate.deployment.config.params,
        &mut prepared.headers,
    );
    let job = response_jobs::prepare_submission(
        state,
        principal,
        input.candidate,
        &mut prepared,
        input.model,
        input.body,
        input.shape,
    )?;
    Ok((prepared, job))
}

pub(super) fn storage_failed(
    trace: &Trace<'_>,
    started: Instant,
    response: HttpResponse,
) -> HttpResponse {
    let body = Json::parse(&response.body).ok();
    let code = body
        .as_ref()
        .and_then(|body| body.get("error"))
        .and_then(|error| error.get("code"))
        .and_then(Json::as_str);
    trace.finish(
        if code == Some("response_identity_pending") {
            "response_identity_pending"
        } else if code == Some("response_recovery_blocked") {
            "response_recovery_blocked"
        } else if response.status == 503 {
            "response_storage_unavailable"
        } else {
            "response_request_admission_rejected"
        },
        response.status,
        started.elapsed(),
    );
    response
}

pub(super) fn begin_submission(
    state: &AppState,
    route_key: &(String, String),
    job: Option<&response_jobs::Context>,
) -> Result<(), HttpResponse> {
    if let Some(job) = job
        && let Err(response) = job.begin_submission()
    {
        release_route_probe(state, route_key);
        return Err(response);
    }
    Ok(())
}

/// Shape one candidate's upstream request, JSON or multipart.
pub(super) fn for_candidate(input: CandidateRequest<'_>) -> Result<PreparedRequest, String> {
    if input.shape == ClientShape::ImageEdit
        && input.body.is_none()
        && plugin_servers::external_account(input.config)
    {
        let content_type = input
            .multipart_content_type
            .ok_or("multipart content type is required")?
            .as_ref()
            .map_err(Clone::clone)?;
        let body = plugin_servers::transport::edit_upload(input.request_body, content_type)?;
        return prepare_json_request(
            input.config,
            input.candidate,
            input.shape,
            input.model,
            &body,
            input.chat_adapter,
            input.session_key,
        );
    }
    let multipart_shape = matches!(
        input.shape,
        ClientShape::ImageEdit | ClientShape::AudioTranscription
    );
    if multipart_shape
        && input.body.is_none()
        && (input.config.kind == "fal"
            || (input.shape == ClientShape::ImageEdit
                && (plugin::active_plugin()
                    .translates_multipart(input.config, input.shape)
                    .unwrap_or(false)
                    || input.config.protocol == "gemini"
                    || input.model.starts_with("gpt-image-")
                    || input.model == "chatgpt-image-latest"
                    || input.model == "reve-image")))
    {
        // Convert uploads to the JSON media fields expected by these adapters.
        let content_type = input
            .multipart_content_type
            .ok_or_else(|| "multipart content type is required".to_string())?
            .as_ref()
            .map_err(Clone::clone)?
            .as_str();
        let body = prepare_media_multipart(
            input.request_body,
            content_type,
            input.config.kind == "fal" && input.model == IDEOGRAM_EDIT_MODEL,
        )?;
        return prepare_json_request(
            input.config,
            input.candidate,
            input.shape,
            input.model,
            &body,
            input.chat_adapter,
            input.session_key,
        );
    }
    if let Some(body) = input.body {
        let mut prepared = prepare_candidate_request(
            input.config,
            input.candidate,
            input.shape,
            input.model,
            body,
            input.chat_adapter,
            input.session_key,
            input.native,
            input.client_anthropic_beta,
        )?;
        if input.shape == ClientShape::SystemOne
            && let Some(content_type) = input.multipart_content_type
        {
            let content_type = content_type.as_ref().map_err(Clone::clone)?;
            systemone::wrap_multipart(&mut prepared, input.request_body, content_type)?;
        }
        return Ok(prepared);
    }
    let content_type = input
        .multipart_content_type
        .expect("multipart content type")
        .as_ref()
        .map_err(Clone::clone)?;
    let mut prepared = prepare_openai_multipart(
        input.config,
        input.path,
        content_type,
        input.request_body,
        input.model,
        &input.candidate.deployment.config.params,
    )?;
    let adapter = provider_adapters::for_model(&input.candidate.provider, input.model);
    provider_adapters::adapt_multipart_request(&mut prepared.body, &adapter);
    let api = provider_adapters::upstream_api(&prepared, input.shape);
    provider_adapters::adapt_request_transport(&mut prepared, input.config, &adapter, &api)?;
    prepared.adapter = Some(adapter);
    Ok(prepared)
}
