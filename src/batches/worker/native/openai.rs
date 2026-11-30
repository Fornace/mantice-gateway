//! OpenAI-compatible Files and Batches API, including Alibaba Model Studio.
//! Contracts: https://developers.openai.com/api/reference/resources/batches
//! https://www.alibabacloud.com/help/en/model-studio/batch-interfaces-compatible-with-openai
use super::*;
mod results;
mod transport;

/// Resume from both retained result files. Parent's output_ready dispatch uses
/// this reader instead of the generic native single-output-file reader.
pub(super) fn downloaded(state: &AppState, lease: &str, job: &mut store::Job) -> BatchResult<()> {
    results::downloaded(state, lease, job)
}

pub(super) fn settle(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    outputs: &[Json],
) -> BatchResult<()> {
    results::settle(state, lease, job, outputs)
}

fn completion_window(state: &AppState, job: &store::Job) -> BatchResult<String> {
    let connection = state.db.connect()?;
    let mut row =
        connection.prepare("SELECT config_json FROM call_batches WHERE batch_id=? AND owner=?")?;
    row.bind_text(1, &job.batch)?;
    row.bind_text(2, required(&job.meta, "owner")?)?;
    if row.step()? != SQLITE_ROW {
        return Err(missing());
    }
    let config = Json::parse(row.text(0).as_bytes())?;
    // The provider, not this adapter, validates its supported completion window.
    Ok(required(&config, "completion_window")?.to_string())
}

fn endpoint(value: &str) -> BatchResult<&'static str> {
    match value {
        "/v1/chat/completions" | "/chat/completions" => Ok("/v1/chat/completions"),
        "/v1/responses" | "/responses" => Ok("/v1/responses"),
        "/v1/embeddings" | "/embeddings" => Ok("/v1/embeddings"),
        _ => Err(invalid("unsupported native OpenAI batch endpoint")),
    }
}

fn save_request(
    state: &AppState,
    job: &mut store::Job,
    suffix: &str,
    filename: &str,
    bytes: &[u8],
) -> BatchResult<()> {
    let id = format!("file_{}_{}", job.id, suffix);
    files::save(
        &state.db,
        required(&job.meta, "owner")?,
        &id,
        filename,
        "batch_upstream",
        bytes,
    )?;
    job.set(&format!("{suffix}_file"), Json::string(id))
}

/// Freeze the JSONL and create request before the billable POST. No uncertain
/// submission is replayed, and no adapter error returns work to synchronous routing.
pub(super) fn prepare_and_submit(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    candidate: &Candidate,
) -> BatchResult<()> {
    if job.state != "preparing" || !job.upstream.is_empty() {
        return Err("native batch submission cannot be replayed".into());
    }
    let config = candidate
        .provider
        .config
        .read()
        .expect("provider config lock")
        .clone();
    let client = transport::Client::new(&config)?;
    let window = completion_window(state, job)?;
    let lines = store::lines(job)?;
    let public_endpoint = required(&job.meta, "endpoint")?;
    let upstream_endpoint = endpoint(
        lines
            .first()
            .and_then(|line| line.get("endpoint"))
            .and_then(Json::as_str)
            .unwrap_or(public_endpoint),
    )?;
    let mut seen = BTreeSet::new();
    let mut input = Vec::new();
    for line in lines {
        let id = required(line, "id")?;
        if !seen.insert(id) {
            return Err("native submitted lines repeat a custom_id".into());
        }
        let line_endpoint = match line.get("endpoint") {
            Some(value) => endpoint(value.as_str().ok_or("native endpoint is not a string")?)?,
            None => endpoint(public_endpoint)?,
        };
        if line_endpoint != upstream_endpoint {
            return Err("native batch mixes upstream endpoints".into());
        }
        let mut body = line.get("wire").ok_or("native wire missing")?.clone();
        let Json::Object(fields) = &mut body else {
            return Err("native wire body is not an object".into());
        };
        // All meaningful inference arguments remain exactly as prepared.
        fields.remove("stream");
        input.extend_from_slice(
            object([
                ("custom_id", Json::string(id)),
                ("method", Json::string("POST")),
                ("url", Json::string(upstream_endpoint)),
                ("body", body),
            ])
            .encode()
            .as_bytes(),
        );
        input.push(b'\n');
    }
    job.set("upstream_endpoint", Json::string(upstream_endpoint))?;
    job.set("api_base", Json::string(&client.base))?;
    save_request(state, job, "input", "openai-batch.jsonl", &input)?;
    store::save(&state.db, lease, job)?;
    let uploaded = client.upload(&input)?;
    store::raw(state, job, "upload", &uploaded)?;
    store::save(&state.db, lease, job)?;
    client::check(&uploaded)?;
    let uploaded = Json::parse(&uploaded.body)?;
    let input_id = required(&uploaded, "id")?;
    job.set("upstream_input_file_id", Json::string(input_id))?;
    let request = object([
        ("input_file_id", Json::string(input_id)),
        ("endpoint", Json::string(upstream_endpoint)),
        ("completion_window", Json::string(&window)),
    ])
    .encode()
    .into_bytes();
    save_request(
        state,
        job,
        "submission_request",
        "openai-batch-create.json",
        &request,
    )?;
    job.state = "submitting".into();
    job.set("submitted_at", Json::number(unix_seconds()))?;
    store::save(&state.db, lease, job)?;
    let response = client.submit(&request)?;
    store::raw(state, job, "submission", &response)?;
    if (400..500).contains(&response.status) {
        job.state = "rejected".into();
    }
    store::save(&state.db, lease, job)?;
    client::check(&response)?;
    let value = Json::parse(&response.body)?;
    // IDs are opaque provider identities, not provider-specific prefixes.
    job.upstream = required(&value, "id")?.into();
    job.state = "in_progress".into();
    job.set("operation", value)?;
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(65)),
    )?;
    store::save(&state.db, lease, job)
}

fn terminal(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "expired" | "cancelled")
}

fn bind_operation(job: &store::Job, value: &Json) -> BatchResult<()> {
    if required(value, "id")? != job.upstream {
        return Err("native poll returned another batch identity".into());
    }
    for (key, binding) in [
        ("input_file_id", "upstream_input_file_id"),
        ("endpoint", "upstream_endpoint"),
    ] {
        if let Some(expected) = job.meta.get(binding).and_then(Json::as_str)
            && required(value, key)? != expected
        {
            return Err(format!("native poll changed submitted {key}").into());
        }
    }
    Ok(())
}

/// Poll before cancelling so already-terminal batches retain their partial
/// results. Durable cancellation intent is not repeated after an uncertain POST.
pub(super) fn progress(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    config: &ProviderConfig,
) -> BatchResult<()> {
    if job.state == "output_ready" {
        return downloaded(state, lease, job);
    }
    if job.state == "rejected" {
        // An explicit Create rejection is durable even if the worker exits
        // before dispatch records it against the submitted lines.
        let bytes = files::content(
            &state.db,
            required(&job.meta, "owner")?,
            required(&job.meta, "submission_file")?,
        )?;
        return store::fail(
            state,
            lease,
            job,
            "native_submission_rejected",
            &String::from_utf8_lossy(&bytes),
        );
    }
    if job.upstream.is_empty() {
        return Err("native batch has no known upstream identity; no replay".into());
    }
    // Poll the actual submitting API root after configuration edits or restart.
    let client = transport::Client::resume(config, required(&job.meta, "api_base")?)?;
    let response = client.poll(&job.upstream)?;
    store::raw(state, job, "poll", &response)?;
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(65)),
    )?;
    store::save(&state.db, lease, job)?;
    client::check(&response)?;
    let value = Json::parse(&response.body)?;
    bind_operation(job, &value)?;
    let status = required(&value, "status")?;
    job.set("operation", value.clone())?;
    store::save(&state.db, lease, job)?;
    if !terminal(status) {
        if store::stopping(&state.db, job)? && job.state != "cancelling" && status != "cancelling" {
            job.state = "cancelling".into();
            store::save(&state.db, lease, job)?;
            let response = client.cancel(&job.upstream)?;
            store::raw(state, job, "cancel", &response)?;
            store::save(&state.db, lease, job)?;
            client::check(&response)?;
        }
        return Ok(());
    }
    for (field, suffix) in [
        ("output_file_id", "output"),
        ("error_file_id", "error_output"),
    ] {
        let id = match value.get(field) {
            None | Some(Json::Null) => continue,
            Some(_) => required(&value, field)?,
        };
        let binding = format!("upstream_{field}");
        if let Some(previous) = job.meta.get(&binding).and_then(Json::as_str) {
            if previous != id {
                return Err(format!("native batch changed {field}; original file retained").into());
            }
            if job
                .meta
                .get(&format!("{suffix}_file"))
                .and_then(Json::as_str)
                .is_some()
                && job
                    .meta
                    .get(&format!("{suffix}_status"))
                    .and_then(Json::as_u64)
                    .is_some_and(|status| (200..300).contains(&status))
            {
                continue;
            }
        }
        job.set(&binding, Json::string(id))?;
        let response = client.download(id)?;
        store::raw(state, job, suffix, &response)?;
        store::save(&state.db, lease, job)?;
        client::check(&response)?;
    }
    // Both original files are durable before any line is settled. A terminal
    // job may legitimately have one file, two files, or neither file.
    job.state = "output_ready".into();
    store::save(&state.db, lease, job)?;
    downloaded(state, lease, job)
}
