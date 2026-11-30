use super::*;

fn new_run_id() -> Result<String, String> {
    let random = secure_random::secret()?;
    Ok(format!(
        "run-{}-{}",
        unix_seconds(),
        random.chars().take(10).collect::<String>()
    ))
}

fn accepted(id: &str) -> HttpResponse {
    let location = format!("/benchmarks/{id}");
    let mut response = HttpResponse::json(
        202,
        object([
            ("id", Json::string(id)),
            ("status", Json::string("queued")),
            ("location", Json::string(&location)),
        ]),
    );
    response.headers.push(("Location".into(), location));
    response
}

fn execute(state: Arc<AppState>, id: String, config: BenchmarkRequest) {
    thread::spawn(move || {
        let result = if config.suite == "pace" {
            run_pace(
                &state,
                &id,
                &config.model,
                config.prompt.as_deref().expect("validated pace prompt"),
            )
        } else {
            run_compatibility(&state, &id, &config.model, &config.apis)
        };
        if let Err(error) = result
            && let Err(store_error) = fail_run_preserving_result(&state.db, &id, &error)
        {
            eprintln!(
                "benchmark run {id} failed: {error}; status persistence failed: {store_error}"
            );
        }
    });
}

fn create_run(
    state: &Arc<AppState>,
    config: BenchmarkRequest,
    source_run_id: Option<&str>,
) -> HttpResponse {
    let id = match new_run_id() {
        Ok(id) => id,
        Err(error) => return HttpResponse::error(500, error),
    };
    if let Err(error) = insert_run(&state.db, &id, &config, source_run_id) {
        return HttpResponse::error(500, error);
    }
    execute(state.clone(), id.clone(), config);
    accepted(&id)
}

pub(crate) fn start(state: &Arc<AppState>, body: &[u8]) -> HttpResponse {
    match BenchmarkRequest::parse(body) {
        Ok(config) => create_run(state, config, None),
        Err(error) => HttpResponse::error(400, error),
    }
}

pub(crate) fn rerun(state: &Arc<AppState>, id: &str) -> HttpResponse {
    let source = match get_run(&state.db, id) {
        Ok(Some(run)) => run,
        Ok(None) => return HttpResponse::error(404, "benchmark run not found"),
        Err(error) => return HttpResponse::error(500, error),
    };
    if !source.is_terminal() {
        return HttpResponse::error(409, "only terminal benchmark runs can be run again");
    }
    let config = match BenchmarkRequest::from_json(&source.config) {
        Ok(config) if config.suite == source.suite && config.model == source.model => config,
        Ok(_) => {
            return HttpResponse::error(500, "stored benchmark config does not match run identity");
        }
        Err(error) => {
            return HttpResponse::error(
                500,
                format!("stored benchmark config is invalid: {error}"),
            );
        }
    };
    create_run(state, config, Some(&source.id))
}

pub(crate) fn archive(database: &Database, id: &str) -> HttpResponse {
    let run = match get_run(database, id) {
        Ok(Some(run)) => run,
        Ok(None) => return HttpResponse::error(404, "benchmark run not found"),
        Err(error) => return HttpResponse::error(500, error),
    };
    if !run.is_terminal() {
        return HttpResponse::error(409, "only terminal benchmark runs can be archived");
    }
    if run.archived_at > 0 {
        return HttpResponse::error(409, "benchmark run is already archived");
    }
    mutate_archive(database, id, true)
}

pub(crate) fn restore(database: &Database, id: &str) -> HttpResponse {
    let run = match get_run(database, id) {
        Ok(Some(run)) => run,
        Ok(None) => return HttpResponse::error(404, "benchmark run not found"),
        Err(error) => return HttpResponse::error(500, error),
    };
    if !run.is_terminal() {
        return HttpResponse::error(409, "only terminal benchmark runs can be restored");
    }
    if run.archived_at == 0 {
        return HttpResponse::error(409, "benchmark run is not archived");
    }
    mutate_archive(database, id, false)
}

fn mutate_archive(database: &Database, id: &str, archived: bool) -> HttpResponse {
    if let Err(error) = set_archived(database, id, archived) {
        return HttpResponse::error(500, error);
    }
    match get_run(database, id) {
        Ok(Some(run)) => HttpResponse::json(200, run.json()),
        Ok(None) => HttpResponse::error(500, "benchmark run disappeared after update"),
        Err(error) => HttpResponse::error(500, error),
    }
}
