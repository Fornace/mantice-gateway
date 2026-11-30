use super::*;

pub(crate) fn handle(state: &AppState, request: &HttpRequest, path: &str) -> Option<HttpResponse> {
    const PREFIX: &str = "/admin/recovery-incidents";
    if path != PREFIX && !path.starts_with(&format!("{PREFIX}/")) {
        return None;
    }
    let ledger = &state.live_events.incidents;
    let response = match (request.method.as_str(), path) {
        ("GET", PREFIX) => snapshot(ledger, ""),
        ("GET", _) => match path.strip_prefix("/admin/recovery-incidents/after/") {
            Some(cursor) if digest(cursor) => snapshot(ledger, cursor),
            _ => HttpResponse::error(404, "incident route not found"),
        },
        ("POST", "/admin/recovery-incidents/claim" | "/admin/recovery-incidents/release") => {
            mutate(ledger, request, path)
        }
        _ => HttpResponse::error(405, "method not allowed"),
    };
    let mut response = response;
    response
        .headers
        .push(("Cache-Control".into(), "no-store".into()));
    Some(response)
}

fn snapshot(ledger: &Ledger, cursor: &str) -> HttpResponse {
    match store::list(&ledger.database, cursor) {
        Ok(Json::Object(mut body)) => {
            body.insert("authority".into(), Json::string("diagnostic_only"));
            body.insert("coverage".into(), Json::string("best_effort_per_process"));
            body.insert("recovery_controller_enabled".into(), Json::Bool(false));
            body.insert("client_turn_verification_required".into(), Json::Bool(true));
            body.insert(
                "observation_healthy".into(),
                Json::Bool(ledger.healthy.load(Ordering::Acquire)),
            );
            body.insert(
                "pending_observations".into(),
                Json::number(ledger.pending.load(Ordering::Acquire)),
            );
            body.insert(
                "dropped_observations".into(),
                Json::number(ledger.dropped.load(Ordering::Acquire)),
            );
            HttpResponse::json(200, Json::Object(body))
        }
        _ => HttpResponse::error(503, "incident storage unavailable"),
    }
}

fn mutate(ledger: &Ledger, request: &HttpRequest, path: &str) -> HttpResponse {
    if request.body.len() > 2_048 {
        return HttpResponse::error(413, "incident command too large");
    }
    let Ok(value) = Json::parse(&request.body) else {
        return HttpResponse::error(400, "invalid JSON");
    };
    let text = |name| value.get(name).and_then(Json::as_str).unwrap_or_default();
    let (scope, request_id) = (text("scope"), text("request_id"));
    if !digest(scope) || !identifier(request_id, 128) {
        return HttpResponse::error(400, "scope and exact request_id are required");
    }
    if path.ends_with("/claim") {
        if !identifier(text("owner"), 128) {
            return HttpResponse::error(400, "owner is required");
        }
        return match lease::claim(ledger, scope, request_id, text("owner")) {
            Ok(Some(body)) => HttpResponse::json(200, body),
            Ok(None) => {
                HttpResponse::error(409, "incident stale, blocked, leased, or budget exhausted")
            }
            Err(_) => HttpResponse::error(503, "incident observations or storage unavailable"),
        };
    }
    let disposition = text("disposition");
    if !identifier(text("lease_token"), 128) || !matches!(disposition, "defer" | "needs_attention")
    {
        return HttpResponse::error(
            400,
            "lease_token and defer/needs_attention disposition required",
        );
    }
    match lease::release(ledger, scope, request_id, text("lease_token"), disposition) {
        Ok(true) => HttpResponse::json(200, object([("released", Json::Bool(true))])),
        Ok(false) => HttpResponse::error(409, "incident or diagnostic lease is stale"),
        Err(_) => HttpResponse::error(503, "incident storage unavailable"),
    }
}

fn digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn identifier(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
}
