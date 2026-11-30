//! Benchmark run validation, immutable history, lifecycle actions, and probes.

mod lifecycle;
mod probe;
mod store;
mod suites;
mod validation;

pub(crate) use lifecycle::*;
pub(crate) use probe::*;
pub(crate) use store::*;
pub(crate) use suites::*;
pub(crate) use validation::*;

use crate::*;

fn method_not_allowed(allowed: &str) -> HttpResponse {
    let mut response = HttpResponse::error(405, "method not allowed");
    response
        .headers
        .push(("Allow".to_string(), allowed.to_string()));
    response
}

fn include_archived(request: &HttpRequest) -> Result<bool, String> {
    let Some((_, raw_query)) = request.path.split_once('?') else {
        return Ok(false);
    };
    let query =
        parse_form(raw_query.as_bytes()).ok_or_else(|| "invalid query string".to_string())?;
    if query.keys().any(|key| key != "include_archived") {
        return Err("only include_archived is supported".to_string());
    }
    match query.get("include_archived").map(String::as_str) {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        Some(_) => Err("include_archived must be true or false".to_string()),
    }
}

fn list(database: &Database, request: &HttpRequest) -> HttpResponse {
    let include = match include_archived(request) {
        Ok(include) => include,
        Err(error) => return HttpResponse::error(400, error),
    };
    match list_runs(database, include) {
        Ok(value) => HttpResponse::json(200, value),
        Err(error) => HttpResponse::error(500, error),
    }
}

fn detail(database: &Database, id: &str) -> HttpResponse {
    match get_run(database, id) {
        Ok(Some(run)) => HttpResponse::json(200, run.json()),
        Ok(None) => HttpResponse::error(404, "benchmark run not found"),
        Err(error) => HttpResponse::error(500, error),
    }
}

fn action_body_is_empty(request: &HttpRequest) -> Result<(), HttpResponse> {
    if request.body.is_empty() {
        Ok(())
    } else {
        Err(HttpResponse::error(
            400,
            "benchmark lifecycle actions do not accept a request body",
        ))
    }
}

pub(crate) fn handle(
    state: &Arc<AppState>,
    request: &HttpRequest,
    path: &str,
) -> Option<HttpResponse> {
    if path == "/admin/benchmarks/runs" {
        return Some(match request.method.as_str() {
            "GET" => list(&state.db, request),
            "POST" => start(state, &request.body),
            _ => method_not_allowed("GET, POST"),
        });
    }
    let tail = path.strip_prefix("/admin/benchmarks/runs/")?;
    if let Some(id) = tail.strip_suffix("/rerun") {
        return Some(if request.method == "POST" {
            action_body_is_empty(request).map_or_else(|response| response, |_| rerun(state, id))
        } else {
            method_not_allowed("POST")
        });
    }
    if let Some(id) = tail.strip_suffix("/restore") {
        return Some(if request.method == "POST" {
            action_body_is_empty(request)
                .map_or_else(|response| response, |_| restore(&state.db, id))
        } else {
            method_not_allowed("POST")
        });
    }
    if tail.is_empty() || tail.contains('/') {
        return Some(HttpResponse::error(404, "benchmark run not found"));
    }
    Some(match request.method.as_str() {
        "GET" => detail(&state.db, tail),
        "DELETE" => archive(&state.db, tail),
        _ => method_not_allowed("GET, DELETE"),
    })
}
