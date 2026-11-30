use super::*;

pub(in crate::batches) fn create(state: &AppState, owner: &str, body: &Json) -> BatchResult<Json> {
    let input = required(body, "input_file_id")?;
    let endpoint = required(body, "endpoint")?;
    if !matches!(
        endpoint,
        "/v1/chat/completions" | "/v1/responses" | "/v1/embeddings" | "/v1/systemone"
    ) {
        return Err(invalid("unsupported batch endpoint"));
    }
    let window = required(body, "completion_window")?;
    let window_hours = window
        .strip_suffix('h')
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|hours| *hours > 0)
        .ok_or_else(|| invalid("completion_window must be a positive hour duration"))?;
    let concurrency = match body.get("max_concurrency") {
        None => 8,
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=64).contains(n))
            .ok_or_else(|| invalid("max_concurrency must be an integer from 1 through 64"))?,
    };
    let prefer_batch = match body.get("prefer_batch") {
        None => true,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| invalid("prefer_batch must be boolean"))?,
    };
    let metadata = body.get("metadata").cloned().unwrap_or(Json::Null);
    if metadata != Json::Null && metadata.as_object().is_none() {
        return Err(invalid("metadata must be an object"));
    }
    let bytes = files::content(&state.db, owner, input)?;
    let info = files::metadata(&state.db, owner, input)?;
    if info.get("purpose").and_then(Json::as_str) != Some("batch") {
        return Err(invalid("input file purpose must be batch"));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| invalid("input file must be UTF-8"))?;
    let mut calls = Vec::new();
    let mut ids = BTreeSet::new();
    for (position, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            return Err(invalid(format!("empty input line {}", position + 1)));
        }
        let call = Json::parse(line.as_bytes())
            .map_err(|e| invalid(format!("line {}: {e}", position + 1)))?;
        let id = required(&call, "custom_id")?;
        if !ids.insert(id.to_string()) {
            return Err(invalid("custom_id must be unique"));
        }
        if required(&call, "method")? != "POST" || required(&call, "url")? != endpoint {
            return Err(invalid("every line must POST to the declared endpoint"));
        }
        let request = call
            .get("body")
            .ok_or_else(|| invalid("line body required"))?;
        let name = required(request, "model")?;
        for key in ["stream", "background"] {
            if let Some(value) = request.get(key) {
                if value.as_bool() != Some(false) {
                    return Err(invalid(format!("{key} must be false in a batch")));
                }
            }
        }
        if endpoint == systemone::PATH {
            systemone::validate_request_body(request.encode().as_bytes()).map_err(invalid)?;
        }
        if owner != "administrator" && !token_allows_model(state, owner, name) {
            return Err(BatchError {
                status: 403,
                message: format!("model {name} is not allowed"),
            });
        }
        calls.push(call);
    }
    if calls.is_empty() {
        return Err(invalid("batch input has no requests"));
    }
    let id = resource_id("batch")?;
    let connection = state.db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut insert=connection.prepare(
        "INSERT INTO call_batches(batch_id,idempotency_key,owner,purpose,suite_id,batch_sha256,call_count,
         status,max_concurrency,routing_revision,price_evidence_digest,config_json,created_at,updated_at,
         input_file_id,endpoint,expires_at,metadata_json,prefer_batch)
         VALUES(?,?,?,'openai_batch','',?,?,'in_progress',?,'','',?,?,?,?,?,?,?,?)")?;
    insert.bind_text(1, &id)?;
    insert.bind_text(2, &id)?;
    insert.bind_text(3, owner)?;
    insert.bind_text(4, &sha256_hex(&bytes))?;
    insert.bind_i64(5, calls.len() as i64)?;
    insert.bind_i64(6, concurrency as i64)?;
    insert.bind_text(7, &body.encode())?;
    insert.bind_i64(8, unix_seconds() as i64)?;
    insert.bind_i64(9, unix_seconds() as i64)?;
    insert.bind_text(10, input)?;
    insert.bind_text(11, endpoint)?;
    insert.bind_i64(
        12,
        unix_seconds()
            .saturating_add(window_hours.saturating_mul(3600))
            .min(i64::MAX as u64) as i64,
    )?;
    insert.bind_text(13, &metadata.encode())?;
    insert.bind_i64(14, i64::from(prefer_batch))?;
    insert.done()?;
    drop(insert);
    changed(&connection)?;
    for (position, call) in calls.iter().enumerate() {
        let mut insert=connection.prepare(
            "INSERT INTO call_batch_items(batch_id,custom_id,position,request_json) VALUES(?,?,?,?)")?;
        insert.bind_text(1, &id)?;
        insert.bind_text(2, required(call, "custom_id")?)?;
        insert.bind_i64(3, position as i64)?;
        insert.bind_text(4, &call.get("body").expect("validated body").encode())?;
        insert.done()?;
        drop(insert);
        changed(&connection)?;
    }
    connection.exec("COMMIT")?;
    get(&state.db, owner, &id)
}
