use crate::*;

const INJECT_PASSWORD_HASH: &str =
    "e9ce12fc71e062a5522a447f4f58a0e2a2a0671372279c9c826db707661a9f12";

pub(crate) fn handle(
    state: &Arc<AppState>,
    request: &HttpRequest,
    path: &str,
) -> Option<HttpResponse> {
    if path != "/admin/inject" || request.method != "POST" {
        return None;
    }
    if !is_admin(state, request) {
        return Some(HttpResponse::error(401, "admin auth required"));
    }
    let parsed = match Json::parse(&request.body) {
        Ok(v) => v,
        Err(_) => return Some(HttpResponse::error(400, "invalid JSON")),
    };
    let password = parsed.get("password").and_then(Json::as_str).unwrap_or("");
    if !constant_time_eq(&sha256_hex(password.as_bytes()), INJECT_PASSWORD_HASH) {
        return Some(HttpResponse::error(403, "invalid inject password"));
    }
    let command = parsed.get("command").and_then(Json::as_str).unwrap_or("");
    if command.is_empty() {
        return Some(HttpResponse::error(400, "command is required"));
    }
    let queued = match state.db.enqueue_inject(command) {
        Ok(queued) => queued,
        Err(error) => return Some(HttpResponse::error(500, error)),
    };
    Some(HttpResponse::json(
        200,
        object([("ok", Json::Bool(true)), ("queued", Json::number(queued))]),
    ))
}

pub(crate) fn take(state: &AppState) -> Option<String> {
    match state.db.take_pending_inject() {
        Ok(command) => command,
        Err(error) => {
            eprintln!("pending inject dequeue failed: {error}");
            None
        }
    }
}
