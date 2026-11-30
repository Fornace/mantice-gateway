use super::*;

fn task_id_from_submit(
    body: &[u8],
) -> Option<(String, VideoTaskKind, Option<String>, Option<String>)> {
    let parsed = Json::parse(body).ok()?;
    // fal queue: {request_id, status: IN_QUEUE, status_url, response_url}
    if let (Some(request_id), Some(status_url)) = (
        parsed.get("request_id").and_then(Json::as_str),
        parsed.get("status_url").and_then(Json::as_str),
    ) {
        return Some((
            request_id.to_string(),
            VideoTaskKind::Fal,
            Some(status_url.to_string()),
            parsed
                .get("response_url")
                .and_then(Json::as_str)
                .map(String::from),
        ));
    }
    // Z.AI style: {id, task_status}
    if let Some(id) = parsed.get("id").and_then(Json::as_str) {
        if parsed.get("task_status").and_then(Json::as_str).is_some() {
            return Some((id.to_string(), VideoTaskKind::Zai, None, None));
        }
    }
    None
}

/// Record a successfully submitted video task. Returns the (possibly rewritten)
/// response body so the client always sees an `id` field.
pub(crate) fn register_from_response(
    state: &AppState,
    config: &ProviderConfig,
    response_body: &[u8],
    owner: &ApiPrincipal,
    gateway_task_id: &str,
) -> Result<Vec<u8>, HttpResponse> {
    let unavailable = || task_journal::reference_unavailable(gateway_task_id, "video");
    let Some((id, kind, poll_url, result_url)) = task_id_from_submit(response_body) else {
        return Err(unavailable());
    };
    let poll_url = match (kind, poll_url) {
        (VideoTaskKind::Fal, Some(url)) => url,
        (VideoTaskKind::Zai, _) => {
            let base = match resolved_provider_base_url(config) {
                Ok(base) => base,
                Err(_) => return Err(unavailable()),
            };
            format!("{base}/async-result/{id}")
        }
        (VideoTaskKind::Fal, None) => return Err(unavailable()),
    };
    let reference = object([
        (
            "protocol",
            Json::string(match kind {
                VideoTaskKind::Fal => "fal",
                VideoTaskKind::Zai => "zai",
            }),
        ),
        ("poll_url", Json::string(&poll_url)),
        (
            "result_url",
            result_url
                .as_deref()
                .map(Json::string)
                .unwrap_or(Json::Null),
        ),
    ]);
    task_journal::save_reference(
        &state.db,
        gateway_task_id,
        owner,
        "video",
        &config.id,
        reference,
    )
    .map_err(|_| unavailable())?;
    state
        .video_tasks
        .0
        .lock()
        .expect("video tasks lock")
        .insert(
            gateway_task_id.to_string(),
            VideoTaskRef {
                owner: owner.clone(),
                kind,
                provider_id: config.id.clone(),
                poll_url,
                result_url,
            },
        );
    // Public handles are gateway-owned; the provider ID is used only upstream.
    if let Ok(Json::Object(mut map)) = Json::parse(response_body) {
        map.insert("id".to_string(), Json::string(gateway_task_id));
        map.insert(
            "status_url".to_string(),
            Json::string(format!("/v1/videos/generations/{gateway_task_id}")),
        );
        return Ok(Json::Object(map).encode().into_bytes());
    }
    Err(unavailable())
}

pub(super) fn restore(
    state: &AppState,
    id: &str,
    principal: &ApiPrincipal,
) -> Result<Option<VideoTaskRef>, String> {
    let Some(stored) = task_journal::load_reference(&state.db, id, principal, "video")? else {
        return Ok(None);
    };
    let kind = match stored.value.get("protocol").and_then(Json::as_str) {
        Some("fal") => VideoTaskKind::Fal,
        Some("zai") => VideoTaskKind::Zai,
        _ => return Err("invalid stored video protocol".to_string()),
    };
    Ok(Some(VideoTaskRef {
        owner: stored.owner,
        kind,
        provider_id: stored.provider_id,
        poll_url: required_json_string(&stored.value, "poll_url")?,
        result_url: stored
            .value
            .get("result_url")
            .and_then(Json::as_str)
            .map(str::to_owned),
    }))
}
