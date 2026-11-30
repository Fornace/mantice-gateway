use super::*;

pub(crate) fn is_resource(path: &str) -> bool {
    path == "/v1/files"
        || path.starts_with("/v1/files/")
        || path == "/v1/batches"
        || path.starts_with("/v1/batches/")
}
pub(crate) fn handle(
    state: &Arc<AppState>,
    request: HttpRequest,
    principal: ApiPrincipal,
) -> HttpResponse {
    match dispatch(state, &request, &principal) {
        Ok(response) => response,
        Err(error) => HttpResponse::error(error.status, error.message),
    }
}
fn dispatch(
    state: &Arc<AppState>,
    request: &HttpRequest,
    principal: &ApiPrincipal,
) -> BatchResult<HttpResponse> {
    let owner = owner(principal)?;
    let (path, query) = request.path.split_once('?').unwrap_or((&request.path, ""));
    let method = request.method.as_str();
    if path == "/v1/files" && method == "POST" {
        return Ok(HttpResponse::json(
            200,
            files::upload(&state.db, &owner, request)?,
        ));
    }
    if let Some(tail) = path.strip_prefix("/v1/files/") {
        if let Some(id) = tail.strip_suffix("/content") {
            if !id.contains('/') && method == "GET" {
                return Ok(HttpResponse::text(
                    200,
                    "application/jsonl",
                    files::content(&state.db, &owner, id)?,
                ));
            }
        } else if !tail.contains('/') && method == "GET" {
            return Ok(HttpResponse::json(
                200,
                files::metadata(&state.db, &owner, tail)?,
            ));
        }
    }
    if path == "/v1/batches" {
        if method == "POST" {
            if !state.generation.control_writes_enabled()
                || state.shutting_down.load(Ordering::Acquire)
            {
                return Err(BatchError {
                    status: 503,
                    message: "gateway generation is not accepting batches".into(),
                });
            }
            let body = Json::parse(&request.body).map_err(invalid)?;
            return Ok(HttpResponse::json(
                200,
                store::create(state, &owner, &body)?,
            ));
        }
        if method == "GET" {
            let params = query
                .split('&')
                .filter_map(|p| p.split_once('='))
                .collect::<HashMap<_, _>>();
            let limit = params
                .get("limit")
                .map(|v| v.parse::<u64>())
                .transpose()
                .map_err(|_| invalid("invalid list limit"))?
                .unwrap_or(20);
            if !(1..=100).contains(&limit) {
                return Err(invalid("list limit must be 1 through 100"));
            }
            return Ok(HttpResponse::json(
                200,
                store::list(
                    &state.db,
                    &owner,
                    limit,
                    params.get("after").copied().unwrap_or(""),
                )?,
            ));
        }
    }
    if let Some(tail) = path.strip_prefix("/v1/batches/") {
        if let Some(id) = tail.strip_suffix("/cancel") {
            if !id.contains('/') && method == "POST" {
                return Ok(HttpResponse::json(
                    200,
                    store::cancel(&state.db, &owner, id)?,
                ));
            }
        } else if !tail.contains('/') && method == "GET" {
            return Ok(HttpResponse::json(
                200,
                store::get(&state.db, &owner, tail)?,
            ));
        }
    }
    Err(missing())
}
