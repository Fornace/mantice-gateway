use super::*;

pub(super) fn admin_users(state: &AppState, request: &HttpRequest) -> HttpResponse {
    let query = request_query(request);
    let key = query.get("range").map(String::as_str).unwrap_or("15m");
    let seconds = match key {
        "15m" => Some(15 * 60),
        "1h" => Some(60 * 60),
        "6h" => Some(6 * 60 * 60),
        "24h" => Some(24 * 60 * 60),
        "7d" => Some(7 * 24 * 60 * 60),
        "all" => None,
        _ => {
            return HttpResponse::error(400, "range must be one of 15m, 1h, 6h, 24h, 7d, all");
        }
    };
    let to_exclusive = unix_seconds().saturating_add(1);
    let from = seconds.map(|window| to_exclusive.saturating_sub(window));
    match user_usage::report(state, key, from, to_exclusive) {
        Ok(report) => private_json(200, report),
        Err(error) => HttpResponse::error(500, error),
    }
}

fn private_json(status: u16, body: Json) -> HttpResponse {
    let mut response = HttpResponse::json(status, body);
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store, private".to_string()));
    response
        .headers
        .push(("Pragma".to_string(), "no-cache".to_string()));
    response
}
