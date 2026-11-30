//! MiniMax admission uses the existing journal; other provider paths are unchanged.
use super::*;

pub(super) fn submission<'a>(
    s: &settlement::Settlement<'a>,
    id: Option<&'a str>,
    owner: &ApiPrincipal,
) -> Result<Option<task_journal::Submission<'a>>, HttpResponse> {
    let config = provider_config(s.candidate);
    let state = s.state;
    let shape = s.shape;
    if config.kind != "minimax" || shape != ClientShape::VideoGeneration {
        return Ok(None);
    }
    let id = id.ok_or_else(|| HttpResponse::error(503, "video task identity unavailable"))?;
    task_journal::reserve(&state.db, id, owner, "video", unix_seconds()).map_err(|error| {
        release_route_probe(state, s.route_key);
        HttpResponse::error(
            503,
            match error {
                task_journal::AdmissionError::Capacity => {
                    "video task journal full; no task submitted"
                }
                task_journal::AdmissionError::Storage => {
                    "video task storage unavailable; no task submitted"
                }
            },
        )
    })?;
    Ok(Some(task_journal::Submission::new(
        &state.db,
        Some(id),
        shape,
    )))
}

pub(super) fn rejected(s: &settlement::Settlement<'_>, response: CurlResponse) -> HttpResponse {
    finish_provider_request(
        &s.candidate.provider,
        RequestHealthOutcome::Neutral,
        s.latency,
    );
    finish_deployment_request(
        &s.candidate.deployment,
        RequestHealthOutcome::Neutral,
        s.latency,
    );
    release_route_probe(s.state, s.route_key);
    s.trace.finish_route(
        s.candidate,
        s.model,
        s.attempt,
        "upstream_rejected",
        response.status,
        s.started.elapsed(),
    );
    // No new fal path or automatic submit replay after a MiniMax response.
    HttpResponse {
        status: response.status,
        content_type: response.content_type,
        headers: Vec::new(),
        body: response.body,
    }
}
