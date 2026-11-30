//! MiniMax task references and provider-native polling, using the shared journal.
use super::*;

pub(super) fn register(
    state: &AppState,
    config: &ProviderConfig,
    body: &[u8],
    owner: &ApiPrincipal,
    id: &str,
) -> Result<Vec<u8>, HttpResponse> {
    let unavailable = || task_journal::reference_unavailable(id, "video");
    let parsed = Json::parse(body).map_err(|_| unavailable())?;
    let task_id = parsed
        .get("task_id")
        .and_then(Json::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(unavailable)?;
    let base = resolved_provider_base_url(config).map_err(|_| unavailable())?;
    let poll_url = format!("{base}/v2/query/video_generation/{}", url_encode(task_id));
    task_journal::save_reference(
        &state.db,
        id,
        owner,
        "video",
        &config.id,
        object([
            ("protocol", Json::string("minimax")),
            ("poll_url", Json::string(&poll_url)),
            ("task_id", Json::string(task_id)),
        ]),
    )
    .map_err(|_| unavailable())?;
    state
        .video_tasks
        .0
        .lock()
        .expect("video tasks lock")
        .insert(
            id.to_string(),
            VideoTaskRef {
                owner: owner.clone(),
                kind: VideoTaskKind::Minimax,
                provider_id: config.id.clone(),
                poll_url,
                result_url: None,
            },
        );
    Ok(document(id, "queued").encode().into_bytes())
}

pub(super) fn restore(
    state: &AppState,
    id: &str,
    principal: &ApiPrincipal,
) -> Result<Option<VideoTaskRef>, String> {
    let Some(reference) = task_journal::load_reference(&state.db, id, principal, "video")? else {
        return Ok(None);
    };
    if reference.value.get("protocol").and_then(Json::as_str) != Some("minimax") {
        return Ok(None);
    }
    Ok(Some(VideoTaskRef {
        owner: reference.owner,
        kind: VideoTaskKind::Minimax,
        provider_id: reference.provider_id,
        poll_url: required_json_string(&reference.value, "poll_url")?,
        result_url: None,
    }))
}

pub(super) fn poll(state: &AppState, id: &str, task: &VideoTaskRef) -> HttpResponse {
    let Some(config) = provider_config(state, &task.provider_id) else {
        return video_error(410, "video task provider no longer exists");
    };
    let mut headers = Vec::new();
    if let Err(error) = apply_provider_auth(&config, &mut headers) {
        return video_error(502, &error);
    }
    let response = match upstream_http::request(
        "GET",
        &task.poll_url,
        &headers,
        &[],
        20_000,
        state.upstream_connect_timeout_ms,
        upstream_http::Limits::default(),
    ) {
        Ok(response) => response,
        Err(error) => return video_error(502, &format!("MiniMax poll failed: {error:?}")),
    };
    if !(200..300).contains(&response.status) {
        // Provider errors stay visible; a GET failure never resubmits a task.
        return HttpResponse {
            status: response.status,
            content_type: response.content_type,
            headers: Vec::new(),
            body: response.body,
        };
    }
    let parsed = match Json::parse(&response.body) {
        Ok(parsed) => parsed,
        Err(error) => return video_error(502, &format!("invalid MiniMax poll JSON: {error}")),
    };
    let provider_task = match parsed.get("task") {
        Some(task) => task,
        None => return video_error(502, "MiniMax poll is missing task"),
    };
    let returned_id = provider_task.get("id").and_then(Json::as_str);
    if returned_id.map(url_encode).as_deref() != task.poll_url.rsplit('/').next() {
        return video_error(502, "MiniMax returned a different task identity");
    }
    let status = match provider_task.get("status").and_then(Json::as_str) {
        Some("queued") => "queued",
        Some("running") => "processing",
        Some("succeeded") => "succeeded",
        Some("failed") => "failed",
        Some("cancelled") => "cancelled",
        _ => return video_error(502, "unknown MiniMax task status"),
    };
    let mut output = document(id, status);
    let Json::Object(fields) = &mut output else {
        unreachable!()
    };
    if status == "succeeded" {
        let url = provider_task
            .get("content")
            .and_then(|content| content.get("url"))
            .and_then(Json::as_str)
            .filter(|url| !url.trim().is_empty());
        let Some(url) = url else {
            return video_error(
                502,
                "MiniMax succeeded without a video URL; poll the existing task",
            );
        };
        fields.insert("video_url".into(), Json::string(url));
        fields.insert("content_type".into(), Json::string("video/mp4"));
    }
    let terminal = matches!(status, "succeeded" | "failed" | "cancelled");
    if terminal {
        if let Some(usage) = provider_task.get("usage") {
            if usage.as_object().is_none() {
                return video_error(502, "invalid MiniMax task usage");
            }
            // Actual upstream measurements only, never a price or a gateway charge.
            fields.insert("provider_usage".into(), usage.clone());
        }
        for key in ["error", "model", "resolution", "duration", "ratio"] {
            if let Some(value) = provider_task.get(key) {
                fields.insert(key.into(), value.clone());
            }
        }
    }
    let response = HttpResponse::json(200, output);
    if !terminal {
        return response;
    }
    match task_journal::finish_response(&state.db, id, "video", response) {
        Ok(response) => {
            state
                .video_tasks
                .0
                .lock()
                .expect("video tasks lock")
                .remove(id);
            response
        }
        Err(_) => video_error(
            503,
            "video result storage unavailable; poll the existing task",
        ),
    }
}

fn document(id: &str, status: &str) -> Json {
    object([
        ("id", Json::string(id)),
        ("status", Json::string(status)),
        (
            "status_url",
            Json::string(format!("/v1/videos/generations/{id}")),
        ),
    ])
}
