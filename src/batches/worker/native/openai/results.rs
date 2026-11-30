//! Keyed settlement of both original JSONL files, including partial terminal jobs.
use super::*;

/// Parent routes provider_kind=openai output_ready jobs here, not through the
/// single-file Gemini reader. Both files are retained separately without reencoding.
pub(super) fn downloaded(state: &AppState, lease: &str, job: &mut store::Job) -> BatchResult<()> {
    let mut outputs = Vec::new();
    for key in ["output_file", "error_output_file"] {
        let Some(file) = job.meta.get(key) else {
            continue;
        };
        let file = file
            .as_str()
            .ok_or("native result file identity is not a string")?;
        let bytes = files::content(&state.db, required(&job.meta, "owner")?, file)?;
        let text =
            std::str::from_utf8(&bytes).map_err(|error| BatchError::from(error.to_string()))?;
        for (position, line) in text.lines().enumerate() {
            outputs.push(Json::parse(line.as_bytes()).map_err(|error| {
                BatchError::from(format!("{key} JSONL line {}: {error}", position + 1))
            })?);
        }
    }
    super::settle(state, lease, job, &outputs)
}

pub(super) fn settle(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    outputs: &[Json],
) -> BatchResult<()> {
    let operation = job
        .meta
        .get("operation")
        .ok_or("native terminal operation missing")?;
    let status = required(operation, "status")?;
    if !super::terminal(status) {
        return Err("native results cannot settle before terminal status".into());
    }
    let lines = store::lines(job)?;
    let mut bindings = BTreeMap::new();
    for line in lines {
        let id = required(line, "id")?;
        if bindings.insert(id, line).is_some() {
            return Err("native submitted lines repeat a custom_id".into());
        }
    }
    // Validate joins across BOTH files before mutating any unfinished line.
    // No count equality: cancelled/expired jobs can omit unexecuted requests.
    let mut seen = BTreeSet::new();
    for output in outputs {
        let id = required(output, "custom_id")?;
        if !bindings.contains_key(id) {
            return Err(
                format!("native output has unknown custom_id {id}; originals retained").into(),
            );
        }
        if !seen.insert(id) {
            return Err(format!("native output repeats custom_id {id}; originals retained").into());
        }
    }
    for output in outputs {
        let id = required(output, "custom_id")?;
        if !store::unfinished(&state.db, job, id)? {
            continue;
        }
        let response = output.get("response");
        let upstream_error = output
            .get("error")
            .is_some_and(|error| !matches!(error, Json::Null));
        let code = response
            .and_then(|response| response.get("status_code"))
            .and_then(Json::as_u64);
        if upstream_error || code.is_some_and(|code| !(200..300).contains(&code)) {
            // Preserve the original provider error, response status/body and
            // upstream request ID instead of replacing them with a generic string.
            queue::finish(&state.db, lease, &job.batch, id, "failed", output)?;
            continue;
        }
        if !code.is_some_and(|code| (200..300).contains(&code)) {
            return Err(format!(
                "native result {id} has no HTTP status or error; originals retained"
            )
            .into());
        }
        let body = response
            .and_then(|response| response.get("body"))
            .filter(|body| matches!(body, Json::Object(_)))
            .ok_or_else(|| BatchError::from(format!("native result {id} has no response body")))?;
        // Usage absence is accounting uncertainty, not an inference failure.
        // Parent normalizes through frozen provider_shape/direct/endpoint.
        settle::settle_line(state, lease, job, bindings[id], body)?;
    }
    let (line_state, code) = match status {
        "cancelled" => ("cancelled", "native_line_cancelled"),
        "expired" => ("expired", "native_line_expired"),
        "failed" => ("failed", "native_batch_failed"),
        _ => ("failed", "native_result_missing"),
    };
    let message = object([
        (
            "message",
            Json::string(
                "terminal native batch did not return a result for this submitted custom_id",
            ),
        ),
        ("operation", operation.clone()),
    ])
    .encode();
    for (id, _) in bindings {
        if !seen.contains(id) && store::unfinished(&state.db, job, id)? {
            queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                line_state,
                &error_line(id, code, &message),
            )?;
        }
    }
    job.state = "finished".into();
    store::save(&state.db, lease, job)
}
