// Video task registry.
//
// Video upstreams (Z.AI, fal, MiniMax) answer POST /v1/videos/generations with an
// async task handle. MiniMax references and terminal results use the task journal;
// legacy Z.AI and fal references remain process-local.
use crate::*;
mod minimax;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum VideoTaskKind {
    /// OpenAI-video-style upstream: poll `{base}/async-result/{id}` (Z.AI).
    Zai,
    /// fal queue API: poll the stored status_url, read the result from response_url.
    Fal,
    /// MiniMax V2: poll the provider-native task query endpoint.
    Minimax,
}

#[derive(Clone)]
pub(crate) struct VideoTaskRef {
    pub(crate) owner: ApiPrincipal,
    pub(crate) kind: VideoTaskKind,
    pub(crate) provider_id: String,
    pub(crate) poll_url: String,
    pub(crate) result_url: Option<String>,
}

#[derive(Default)]
pub(crate) struct VideoTaskMap(pub(crate) Mutex<HashMap<String, VideoTaskRef>>);

impl VideoTaskMap {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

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
    if config.kind == "minimax" {
        return minimax::register(state, config, response_body, owner, gateway_task_id);
    }
    let Some((id, kind, poll_url, result_url)) = task_id_from_submit(response_body) else {
        return Ok(response_body.to_vec());
    };
    let poll_url = match (kind, poll_url) {
        (VideoTaskKind::Fal, Some(url)) => url,
        (VideoTaskKind::Zai, _) => {
            let base = match resolved_provider_base_url(config) {
                Ok(base) => base,
                Err(_) => return Ok(response_body.to_vec()),
            };
            format!("{base}/async-result/{id}")
        }
        (VideoTaskKind::Fal, None) | (VideoTaskKind::Minimax, _) => {
            return Ok(response_body.to_vec());
        }
    };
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
    Ok(response_body.to_vec())
}

pub(crate) fn provider_bearer_token(config: &ProviderConfig) -> Option<String> {
    credential_string(&config.credential, "api_key")
        .or_else(|| credential_string(&config.credential, "token"))
}

fn video_error(status: u16, message: &str) -> HttpResponse {
    HttpResponse::error(status, message)
}

pub(crate) fn provider_config(state: &AppState, provider_id: &str) -> Option<ProviderConfig> {
    let providers = state.providers.read().expect("providers lock");
    providers
        .iter()
        .find(|p| p.config.read().expect("provider config lock").id == provider_id)
        .map(|p| p.config.read().expect("provider config lock").clone())
}

/// Serve GET /v1/videos/generations/{id}: poll the upstream that owns the task
/// and return a normalized status document:
///   {id, status: processing|succeeded|failed, video_url?, content_type?}
pub(crate) fn poll(state: &AppState, id: &str, principal: &ApiPrincipal) -> HttpResponse {
    let task = state
        .video_tasks
        .0
        .lock()
        .expect("video tasks lock")
        .get(id)
        .filter(|task| principal.can_poll_task_owned_by(&task.owner))
        .cloned();
    let task = match task {
        Some(task) => Some(task),
        None => {
            match task_journal::terminal_response(&state.db, id, principal, "video") {
                Ok(Some(response)) => return response,
                Ok(None) => {}
                Err(_) => return video_error(503, "video task storage unavailable"),
            }
            match minimax::restore(state, id, principal) {
                Ok(task) => task,
                Err(_) => return video_error(503, "video task reference unavailable"),
            }
        }
    };
    let Some(task) = task else {
        return video_error(404, "unknown video task id");
    };
    if task.kind == VideoTaskKind::Minimax {
        return minimax::poll(state, id, &task);
    }
    let providers = state.providers.read().expect("providers lock");
    let provider = providers
        .iter()
        .find(|p| p.config.read().expect("provider config lock").id == task.provider_id)
        .map(|p| p.config.read().expect("provider config lock").clone());
    drop(providers);
    let Some(config) = provider else {
        state
            .video_tasks
            .0
            .lock()
            .expect("video tasks lock")
            .remove(id);
        return video_error(410, "video task provider no longer exists");
    };
    let auth_header = match task.kind {
        VideoTaskKind::Zai | VideoTaskKind::Minimax => (
            "Authorization".to_string(),
            format!(
                "Bearer {}",
                provider_bearer_token(&config).unwrap_or_else(|| "missing".to_string())
            ),
        ),
        VideoTaskKind::Fal => (
            "Authorization".to_string(),
            format!(
                "Key {}",
                provider_bearer_token(&config).unwrap_or_else(|| "missing".to_string())
            ),
        ),
    };
    let response = upstream_http::request(
        "GET",
        &task.poll_url,
        &[auth_header],
        &[],
        20_000,
        state.upstream_connect_timeout_ms,
        upstream_http::Limits::default(),
    );
    let response = match response {
        Ok(response) if (200..300).contains(&response.status) => Ok(response),
        Ok(response) => Err(video_error(
            502,
            &format!(
                "video poll upstream error ({}): {}",
                response.status,
                String::from_utf8_lossy(
                    upstream_http::error_body_prefix(&response.body).as_bytes()
                )
            ),
        )),
        Err(error) => Err(video_error(
            502,
            &format!("video poll request failed: {error:?}"),
        )),
    };
    let response = match response {
        Ok(response) => response,
        Err(response) => return response,
    };
    let parsed = match Json::parse(&response.body) {
        Ok(value) => value,
        Err(error) => return video_error(502, &format!("invalid poll JSON: {error}")),
    };
    match task.kind {
        VideoTaskKind::Fal => poll_fal(state, id, &task, &parsed),
        VideoTaskKind::Zai => poll_zai(state, id, &parsed),
        VideoTaskKind::Minimax => unreachable!("MiniMax polling dispatched above"),
    }
}

fn status_response(id: &str, status: &str) -> HttpResponse {
    HttpResponse::json(
        200,
        object([("id", Json::string(id)), ("status", Json::string(status))]),
    )
}

fn succeeded_response(id: &str, video_url: &str, content_type: Option<&str>) -> HttpResponse {
    HttpResponse::json(
        200,
        object([
            ("id", Json::string(id)),
            ("status", Json::string("succeeded")),
            ("video_url", Json::string(video_url)),
            (
                "content_type",
                Json::string(content_type.unwrap_or("video/mp4")),
            ),
        ]),
    )
}

fn poll_fal(state: &AppState, id: &str, task: &VideoTaskRef, parsed: &Json) -> HttpResponse {
    let status = parsed.get("status").and_then(Json::as_str).unwrap_or("");
    match status {
        "COMPLETED" => {
            let result_url = task
                .result_url
                .clone()
                .ok_or_else(|| video_error(502, "fal task completed without a result URL"));
            let result_url = match result_url {
                Ok(url) => url,
                Err(response) => return response,
            };
            let provider = provider_config(state, &task.provider_id);
            let auth_header = (
                "Authorization".to_string(),
                format!(
                    "Key {}",
                    provider
                        .as_ref()
                        .and_then(provider_bearer_token)
                        .unwrap_or_else(|| "missing".to_string())
                ),
            );
            let response = upstream_http::request(
                "GET",
                &result_url,
                &[auth_header],
                &[],
                20_000,
                3_000,
                upstream_http::Limits::default(),
            );
            let Ok(response) = response else {
                return video_error(
                    502,
                    "fal result fetch failed; retry polling the existing task",
                );
            };
            if !(200..300).contains(&response.status) {
                return video_error(
                    502,
                    &format!("fal result fetch failed ({})", response.status),
                );
            }
            let Ok(result) = Json::parse(&response.body) else {
                return video_error(502, "invalid fal result JSON");
            };
            let video = result.get("video");
            let url = video
                .and_then(|v| v.get("url"))
                .and_then(Json::as_str)
                .filter(|url| !url.trim().is_empty());
            match url {
                Some(url) => {
                    state
                        .video_tasks
                        .0
                        .lock()
                        .expect("video tasks lock")
                        .remove(id);
                    succeeded_response(
                        id,
                        url,
                        video
                            .and_then(|v| v.get("content_type"))
                            .and_then(Json::as_str),
                    )
                }
                None => video_error(
                    502,
                    "fal result has no video URL; retry polling the existing task",
                ),
            }
        }
        "FAILED" => {
            state
                .video_tasks
                .0
                .lock()
                .expect("video tasks lock")
                .remove(id);
            video_error(502, "fal video task failed")
        }
        other => {
            let _ = other;
            status_response(id, "processing")
        }
    }
}

fn poll_zai(state: &AppState, id: &str, parsed: &Json) -> HttpResponse {
    let task_status = parsed
        .get("task_status")
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_uppercase();
    match task_status.as_str() {
        "SUCCESS" => {
            let url = parsed
                .get("video_result")
                .and_then(Json::as_array)
                .and_then(|items| items.first())
                .and_then(|item| item.get("url"))
                .and_then(Json::as_str)
                .filter(|url| !url.trim().is_empty());
            match url {
                Some(url) => {
                    state
                        .video_tasks
                        .0
                        .lock()
                        .expect("video tasks lock")
                        .remove(id);
                    succeeded_response(id, url, Some("video/mp4"))
                }
                None => video_error(
                    502,
                    "Z.AI result has no video URL; retry polling the existing task",
                ),
            }
        }
        "FAIL" => {
            state
                .video_tasks
                .0
                .lock()
                .expect("video tasks lock")
                .remove(id);
            video_error(502, "Z.AI video task failed")
        }
        _ => status_response(id, "processing"),
    }
}
