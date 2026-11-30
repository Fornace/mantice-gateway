//! Media task registry for asynchronous video editing and dubbing.
//!
//! Media upstreams (fal queue API) answer `POST /v1/media/tasks` with an async
//! task handle, and clients poll for the result. The gateway remembers which
//! provider holds each task and serves a normalized status poll on
//! `GET /v1/media/tasks/{id}`. Task references are in-memory; losing the map
//! on restart means a client must resubmit.
use crate::*;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone)]
pub(crate) struct MediaTaskRef {
    pub(crate) owner: ApiPrincipal,
    pub(crate) provider_id: String,
    pub(crate) poll_url: String,
    pub(crate) result_url: Option<String>,
}

#[derive(Default)]
pub(crate) struct MediaTaskMap(pub(crate) Mutex<HashMap<String, MediaTaskRef>>);

impl MediaTaskMap {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

/// Record a successfully submitted media task. Returns the (possibly
/// rewritten) response body so the client always sees `id`, `status`, and
/// `status_url` fields.
pub(crate) fn register_from_response(
    tasks: &MediaTaskMap,
    provider_id: &str,
    response_body: &[u8],
    owner: &ApiPrincipal,
    gateway_task_id: &str,
) -> Vec<u8> {
    let Ok(parsed) = Json::parse(response_body) else {
        return response_body.to_vec();
    };
    let (Some(_request_id), Some(status_url)) = (
        parsed.get("request_id").and_then(Json::as_str),
        parsed.get("status_url").and_then(Json::as_str),
    ) else {
        return response_body.to_vec();
    };
    let status_url = status_url.to_string();
    tasks.0.lock().expect("media tasks lock").insert(
        gateway_task_id.to_string(),
        MediaTaskRef {
            owner: owner.clone(),
            provider_id: provider_id.to_string(),
            poll_url: status_url,
            result_url: parsed
                .get("response_url")
                .and_then(Json::as_str)
                .map(String::from),
        },
    );
    let mut output = parsed;
    if let Json::Object(map) = &mut output {
        map.insert("id".to_string(), Json::string(gateway_task_id));
        map.insert("status".to_string(), Json::string("queued"));
        map.insert(
            "status_url".to_string(),
            Json::string(format!("{MEDIA_TASKS_PATH}/{gateway_task_id}")),
        );
    }
    output.encode().into_bytes()
}

/// Serve GET /v1/media/tasks/{id}: poll the upstream that owns the task and
/// return a normalized status document:
///   {id, status: queued|processing|succeeded|failed, outputs?, error?}
pub(crate) fn poll(state: &AppState, id: &str, principal: &ApiPrincipal) -> HttpResponse {
    let task = state
        .media_tasks
        .0
        .lock()
        .expect("media tasks lock")
        .get(id)
        .filter(|task| principal.can_poll_task_owned_by(&task.owner))
        .cloned();
    let Some(task) = task else {
        return media_task_error(404, "unknown media task id");
    };
    let config = match crate::video_tasks::provider_config(state, &task.provider_id) {
        Some(config) => config,
        None => {
            state
                .media_tasks
                .0
                .lock()
                .expect("media tasks lock")
                .remove(id);
            return media_task_error(410, "media task provider no longer exists");
        }
    };
    let auth_header = (
        "Authorization".to_string(),
        format!(
            "Key {}",
            crate::video_tasks::provider_bearer_token(&config)
                .unwrap_or_else(|| "missing".to_string())
        ),
    );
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
        Ok(response) if (200..300).contains(&response.status) => response,
        Ok(response) => {
            return media_task_error(
                502,
                &format!(
                    "media task poll upstream error ({}): {}",
                    response.status,
                    String::from_utf8_lossy(
                        upstream_http::error_body_prefix(&response.body).as_bytes()
                    )
                ),
            );
        }
        Err(error) => {
            return media_task_error(502, &format!("media task poll request failed: {error:?}"));
        }
    };
    let parsed = match Json::parse(&response.body) {
        Ok(value) => value,
        Err(error) => {
            return media_task_error(502, &format!("invalid media task poll JSON: {error}"));
        }
    };
    poll_fal(state, id, &task, &config, &parsed)
}

fn poll_fal(
    state: &AppState,
    id: &str,
    task: &MediaTaskRef,
    config: &ProviderConfig,
    parsed: &Json,
) -> HttpResponse {
    let status = parsed.get("status").and_then(Json::as_str).unwrap_or("");
    match status {
        "COMPLETED" => {
            let Some(result_url) = task.result_url.clone() else {
                return failed_response(
                    &state.media_tasks,
                    id,
                    "media task completed without a result URL",
                );
            };
            let auth_header = (
                "Authorization".to_string(),
                format!(
                    "Key {}",
                    crate::video_tasks::provider_bearer_token(config)
                        .unwrap_or_else(|| "missing".to_string())
                ),
            );
            let response = match upstream_http::request(
                "GET",
                &result_url,
                &[auth_header],
                &[],
                20_000,
                3_000,
                upstream_http::Limits::default(),
            ) {
                Ok(response) => response,
                Err(_) => {
                    // Fetching a result is not executing the paid task. Keep
                    // its handle so another GET can recover without resubmission.
                    return media_task_error(
                        502,
                        "media task result retrieval failed; retry polling the existing task",
                    );
                }
            };
            if !(200..300).contains(&response.status) {
                if matches!(response.status, 408 | 425 | 429 | 500..=599)
                    && !is_content_moderation_refusal(&response.body)
                {
                    return media_task_error(
                        502,
                        &format!(
                            "media task result unavailable ({}); retry polling the existing task",
                            response.status
                        ),
                    );
                }
                // fal reports request-time validation errors (e.g. a video that
                // is too small for the model) only when the result URL is
                // fetched: the task is COMPLETED but the body is an error.
                // That is a terminal task failure, not a gateway error.
                return failed_response(
                    &state.media_tasks,
                    id,
                    &format!(
                        "upstream rejected the media task ({}): {}",
                        response.status,
                        String::from_utf8_lossy(
                            upstream_http::error_body_prefix(&response.body).as_bytes()
                        )
                    ),
                );
            }
            let result = match Json::parse(&response.body) {
                Ok(result) => result,
                Err(_) => {
                    return media_task_error(
                        502,
                        "invalid media task result JSON; retry polling the existing task",
                    );
                }
            };
            state
                .media_tasks
                .0
                .lock()
                .expect("media tasks lock")
                .remove(id);
            succeeded_response(id, &result)
        }
        "FAILED" | "ERROR" | "CANCELLED" => {
            let detail = parsed
                .get("error")
                .and_then(Json::as_str)
                .unwrap_or("media task failed upstream");
            failed_response(&state.media_tasks, id, detail)
        }
        _ => HttpResponse::json(
            200,
            object([
                ("id", Json::string(id)),
                ("status", Json::string("processing")),
            ]),
        ),
    }
}

fn succeeded_response(id: &str, result: &Json) -> HttpResponse {
    let mut fields = BTreeMap::new();
    fields.insert("id".to_string(), Json::string(id));
    fields.insert("status".to_string(), Json::string("succeeded"));
    if let Some(video) = result.get("video") {
        if let Some(url) = video.get("url").and_then(Json::as_str) {
            fields.insert("video_url".to_string(), Json::string(url));
        }
        if let Some(content_type) = video.get("content_type").and_then(Json::as_str) {
            fields.insert("content_type".to_string(), Json::string(content_type));
        }
    }
    if let Some(audio) = result.get("audio") {
        if let Some(url) = audio.get("url").and_then(Json::as_str) {
            fields.insert("audio_url".to_string(), Json::string(url));
        }
    }
    if let Some(video) = result.get("dubbed_video") {
        if let Some(url) = video.get("url").and_then(Json::as_str) {
            fields.insert("video_url".to_string(), Json::string(url));
        }
    }
    if let Some(text) = result.get("text").and_then(Json::as_str) {
        fields.insert("text".to_string(), Json::string(text));
    }
    if fields.len() == 2 {
        fields.insert("result".to_string(), result.clone());
    }
    HttpResponse::json(200, Json::Object(fields))
}

fn media_task_error(status: u16, message: &str) -> HttpResponse {
    HttpResponse::error(status, message)
}

/// Terminal task failure: remove the task and answer with the documented
/// failed document so polling clients see the task state, not a gateway 5xx.
fn failed_response(tasks: &MediaTaskMap, id: &str, detail: &str) -> HttpResponse {
    tasks.0.lock().expect("media tasks lock").remove(id);
    HttpResponse::json(
        200,
        object([
            ("id", Json::string(id)),
            ("status", Json::string("failed")),
            ("error", Json::string(detail)),
        ]),
    )
}
