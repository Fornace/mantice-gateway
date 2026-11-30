use crate::*;

use super::{quick_error, rewrite_sync, status};

const TABLE: &str = "model_adapter_runs";

pub(super) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS model_adapter_runs(
          id TEXT PRIMARY KEY,provider_id TEXT NOT NULL,model TEXT NOT NULL,status TEXT NOT NULL,
          http_status INTEGER NOT NULL,result_json TEXT NOT NULL,error TEXT NOT NULL,
          created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL
        ); CREATE INDEX IF NOT EXISTS model_adapter_runs_created_idx
          ON model_adapter_runs(created_at DESC);
        CREATE UNIQUE INDEX IF NOT EXISTS model_adapter_runs_active_idx
          ON model_adapter_runs(provider_id,model) WHERE status IN ('queued','executing');
        UPDATE model_adapter_runs SET status='failed',error='Interrupted by a service restart; retry Build adapter.',updated_at=strftime('%s','now')
          WHERE status IN ('queued','executing');",
    )
}

fn run_json(statement: &DbStatement) -> Json {
    object([
        ("id", Json::string(statement.text(0))),
        ("provider_id", Json::string(statement.text(1))),
        ("model", Json::string(statement.text(2))),
        ("status", Json::string(statement.text(3))),
        (
            "http_status",
            Json::number(statement.integer(4).max(0) as u64),
        ),
        (
            "result",
            Json::parse(statement.text(5).as_bytes()).unwrap_or(Json::Null),
        ),
        ("error", Json::string(statement.text(6))),
        (
            "created_at",
            Json::number(statement.integer(7).max(0) as u64),
        ),
        (
            "updated_at",
            Json::number(statement.integer(8).max(0) as u64),
        ),
    ])
}

fn select(database: &Database, sql: &str, values: &[&str]) -> Result<Option<Json>, String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(sql)?;
    for (index, value) in values.iter().enumerate() {
        statement.bind_text((index + 1) as i32, value)?;
    }
    Ok((statement.step()? == SQLITE_ROW).then(|| run_json(&statement)))
}

fn get(database: &Database, id: &str) -> Result<Option<Json>, String> {
    select(
        database,
        &format!(
            "SELECT id,provider_id,model,status,http_status,result_json,error,created_at,updated_at FROM {TABLE} WHERE id=?"
        ),
        &[id],
    )
}

fn active(database: &Database, provider: &str, model: &str) -> Result<Option<Json>, String> {
    select(
        database,
        &format!(
            "SELECT id,provider_id,model,status,http_status,result_json,error,created_at,updated_at FROM {TABLE} WHERE provider_id=? AND model=? AND status IN ('queued','executing') ORDER BY created_at DESC LIMIT 1"
        ),
        &[provider, model],
    )
}

fn insert(database: &Database, id: &str, provider: &str, model: &str) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(&format!(
        "INSERT INTO {TABLE}(id,provider_id,model,status,http_status,result_json,error,created_at,updated_at) VALUES(?,?,?,'queued',0,'null','',?,?)"
    ))?;
    statement.bind_text(1, id)?;
    statement.bind_text(2, provider)?;
    statement.bind_text(3, model)?;
    statement.bind_i64(4, unix_seconds() as i64)?;
    statement.bind_i64(5, unix_seconds() as i64)?;
    statement.done()
}

fn update(
    database: &Database,
    id: &str,
    status: &str,
    http_status: u16,
    result: &Json,
    error: &str,
) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(&format!(
        "UPDATE {TABLE} SET status=?,http_status=?,result_json=?,error=?,updated_at=? WHERE id=?"
    ))?;
    statement.bind_text(1, status)?;
    statement.bind_i64(2, http_status as i64)?;
    statement.bind_text(3, &result.encode())?;
    statement.bind_text(4, error)?;
    statement.bind_i64(5, unix_seconds() as i64)?;
    statement.bind_text(6, id)?;
    statement.done()
}

fn fields(body: &[u8]) -> Result<(String, String), HttpResponse> {
    let value = Json::parse(body).map_err(|error| HttpResponse::error(400, error))?;
    let provider = value
        .get("provider_id")
        .and_then(Json::as_str)
        .ok_or_else(|| HttpResponse::error(400, "provider_id is required"))?;
    let model = value
        .get("model")
        .and_then(Json::as_str)
        .ok_or_else(|| HttpResponse::error(400, "model is required"))?;
    Ok((provider.to_string(), model.to_string()))
}

fn preflight(state: &AppState, provider: &str, requested: &str) -> Result<String, HttpResponse> {
    let Some(model) = status::registered_model(state, provider, requested) else {
        return Err(quick_error(
            404,
            "model_not_registered",
            "Register or discover this provider model first.",
        ));
    };
    if model == "*" {
        return Err(quick_error(
            409,
            "concrete_model_required",
            "Discover or route one concrete model or voice, then retry.",
        ));
    }
    let routing = state.routing.read().expect("routing lock");
    if flash_judge_groups(&routing).is_empty() {
        return Err(quick_error(
            409,
            "flash_model_required",
            "Add one enabled public Flash/Fast chat model, then retry.",
        ));
    }
    let deployed = routing.deployments.iter().any(|deployment| {
        deployment.enabled
            && deployment.provider_id == provider
            && (deployment.upstream_model == model || deployment.upstream_model == "*")
    });
    if !deployed {
        return Err(quick_error(
            409,
            "deployment_required",
            "Add this model to an enabled route, then retry.",
        ));
    }
    Ok(model)
}

fn accepted(run: Json) -> HttpResponse {
    let id = run.get("id").and_then(Json::as_str).unwrap_or("");
    let mut response = HttpResponse::json(
        202,
        object([
            ("id", Json::string(id)),
            (
                "status",
                run.get("status").cloned().unwrap_or(Json::string("queued")),
            ),
            (
                "status_url",
                Json::string(format!("/admin/model-adapters/runs/{id}")),
            ),
        ]),
    );
    response.headers.push((
        "Location".to_string(),
        format!("/admin/model-adapters/runs/{id}"),
    ));
    response
}

pub(super) fn start(state: &Arc<AppState>, body: &[u8]) -> HttpResponse {
    let (provider, requested) = match fields(body) {
        Ok(fields) => fields,
        Err(response) => return response,
    };
    let model = match preflight(state, &provider, &requested) {
        Ok(model) => model,
        Err(response) => return response,
    };
    if let Ok(Some(run)) = active(&state.db, &provider, &model) {
        return accepted(run);
    }
    let id = format!(
        "adapter-{}-{}",
        unix_seconds(),
        secure_random::secret()
            .unwrap_or_else(|_| unix_seconds().to_string())
            .chars()
            .take(10)
            .collect::<String>()
    );
    if let Err(error) = insert(&state.db, &id, &provider, &model) {
        if let Ok(Some(run)) = active(&state.db, &provider, &model) {
            return accepted(run);
        }
        return HttpResponse::error(500, error);
    }
    let payload = object([
        ("provider_id", Json::string(provider)),
        ("model", Json::string(model)),
    ])
    .encode()
    .into_bytes();
    let worker = state.clone();
    let run_id = id.clone();
    thread::spawn(move || {
        if update(&worker.db, &run_id, "executing", 0, &Json::Null, "").is_err() {
            return;
        }
        let response = rewrite_sync(&worker, &payload);
        let result = Json::parse(&response.body)
            .unwrap_or_else(|_| Json::string(String::from_utf8_lossy(&response.body)));
        let succeeded = (200..300).contains(&response.status);
        let error = result
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Json::as_str)
            .unwrap_or("");
        let _ = update(
            &worker.db,
            &run_id,
            if succeeded { "succeeded" } else { "failed" },
            response.status,
            &result,
            error,
        );
    });
    accepted(object([
        ("id", Json::string(id)),
        ("status", Json::string("queued")),
    ]))
}

pub(super) fn handle(
    state: &Arc<AppState>,
    request: &HttpRequest,
    path: &str,
) -> Option<HttpResponse> {
    let id = path.strip_prefix("/admin/model-adapters/runs/")?;
    Some(match request.method.as_str() {
        "GET" => match get(&state.db, id) {
            Ok(Some(run)) => HttpResponse::json(200, run),
            Ok(None) => HttpResponse::error(404, "adapter run not found"),
            Err(error) => HttpResponse::error(500, error),
        },
        _ => HttpResponse::error(405, "method not allowed"),
    })
}
