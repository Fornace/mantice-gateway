//! Anthropic Message Batches through the gateway's bounded transport.
use super::*;

/// Anthropic accepts a custom_id of at most 64 bytes from [a-zA-Z0-9_-].
/// Mantice custom_ids reach 256 bytes, so ids outside the upstream pattern
/// join through a deterministic hash binding frozen into the job lines.
fn native_custom_id(id: &str) -> String {
    let fits = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if fits {
        id.to_string()
    } else {
        format!("m{}", &sha256_hex(id.as_bytes())[..32])
    }
}
pub(super) fn bind_native_ids(lines: Vec<Json>) -> BatchResult<Vec<Json>> {
    let mut seen = BTreeSet::new();
    lines
        .into_iter()
        .map(|mut line| {
            let native = native_custom_id(required(&line, "id")?);
            if !seen.insert(native.clone()) {
                return Err("native custom id collision within submission"
                    .to_string()
                    .into());
            }
            let Json::Object(fields) = &mut line else {
                return Err("native line binding is not an object".to_string().into());
            };
            fields.insert("native_id".into(), Json::string(native));
            Ok(line)
        })
        .collect()
}

pub(super) struct Client {
    base: String,
    headers: Vec<(String, String)>,
    timeout: u64,
}
impl Client {
    pub(super) fn new(config: &ProviderConfig) -> BatchResult<Self> {
        let base = resolved_provider_base_url(config)?
            .trim_end_matches('/')
            .to_string();
        let mut headers = vec![
            ("Content-Type".into(), "application/json".into()),
            ("anthropic-version".into(), "2023-06-01".into()),
        ];
        apply_provider_auth(config, &mut headers)?;
        Ok(Self {
            base,
            headers,
            timeout: config.timeout_ms,
        })
    }
    /// Every URL is built from the configured origin and a validated batch
    /// id, so credentials never travel to another origin.
    fn request(&self, method: &str, path: &str, body: &[u8]) -> BatchResult<CurlResponse> {
        upstream_http::request(
            method,
            &format!("{}{}", self.base, path),
            &self.headers,
            body,
            self.timeout,
            15_000,
            upstream_http::Limits::batch(),
        )
        .map_err(|error| BatchError::from(error.to_string()))
    }
    pub(super) fn submit(&self, body: &[u8]) -> BatchResult<CurlResponse> {
        self.request("POST", "/v1/messages/batches", body)
    }
    pub(super) fn poll(&self, id: &str) -> BatchResult<CurlResponse> {
        self.request("GET", &format!("/v1/messages/batches/{id}"), &[])
    }
    pub(super) fn cancel(&self, id: &str) -> BatchResult<CurlResponse> {
        self.request("POST", &format!("/v1/messages/batches/{id}/cancel"), &[])
    }
    pub(super) fn results(&self, id: &str) -> BatchResult<CurlResponse> {
        self.request("GET", &format!("/v1/messages/batches/{id}/results"), &[])
    }
}
fn check(response: &CurlResponse) -> BatchResult<()> {
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "Anthropic HTTP {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        )
        .into());
    }
    Ok(())
}

/// The exact submission body is a principal-owned immutable file; the
/// committed submitting state precedes the billable POST and is never replayed.
pub(super) fn prepare_and_submit(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    candidate: &Candidate,
) -> BatchResult<()> {
    let config = candidate
        .provider
        .config
        .read()
        .expect("provider config lock")
        .clone();
    let client = Client::new(&config)?;
    let mut requests = Vec::new();
    for line in store::lines(job)? {
        let mut params = line.get("wire").ok_or("native wire missing")?.clone();
        // Batch lines are nonstreaming.
        if let Json::Object(fields) = &mut params {
            fields.remove("stream");
        }
        // Unmarked requests get the shared cache chain breakpoints so batch
        // traffic enjoys the same prefix caching as interactive traffic.
        crate::prepare::anthropic_cache::apply_cache_breakpoints(&mut params, false);
        requests.push(object([
            ("custom_id", Json::string(required(line, "native_id")?)),
            ("params", params),
        ]));
    }
    let input = object([("requests", Json::Array(requests))])
        .encode()
        .into_bytes();
    let input_id = format!("file_{}_input", job.id);
    files::save(
        &state.db,
        required(&job.meta, "owner")?,
        &input_id,
        "anthropic-batch.json",
        "batch_upstream",
        &input,
    )?;
    job.set("input_file", Json::string(input_id))?;
    store::save(&state.db, lease, job)?;
    job.state = "submitting".into();
    job.set("submitted_at", Json::number(unix_seconds()))?;
    store::save(&state.db, lease, job)?;
    let response = client.submit(&input)?;
    store::raw(state, job, "submission", &response)?;
    if (400..500).contains(&response.status) {
        job.state = "rejected".into();
    }
    store::save(&state.db, lease, job)?;
    check(&response)?;
    let value = Json::parse(&response.body)?;
    let id = required(&value, "id")?;
    job.upstream = id.into();
    job.state = "in_progress".into();
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(15)),
    )?;
    store::save(&state.db, lease, job)
}

/// Poll the message batch to terminal state, then settle from its results.
/// Polling precedes cancellation because Anthropic rejects cancelling a
/// batch that already ended; cancellation intent persists before the POST.
pub(super) fn progress(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    config: &ProviderConfig,
) -> BatchResult<()> {
    let client = Client::new(config)?;
    let response = client.poll(&job.upstream)?;
    store::raw(state, job, "poll", &response)?;
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(30)),
    )?;
    store::save(&state.db, lease, job)?;
    check(&response)?;
    let value = Json::parse(&response.body)?;
    if value.get("processing_status").and_then(Json::as_str) != Some("ended") {
        if store::stopping(&state.db, job)? && job.state != "cancelling" {
            job.state = "cancelling".into();
            store::save(&state.db, lease, job)?;
            let response = client.cancel(&job.upstream)?;
            store::raw(state, job, "cancel", &response)?;
            store::save(&state.db, lease, job)?;
            check(&response)?;
        }
        return Ok(());
    }
    job.set("operation", value.clone())?;
    let response = client.results(&job.upstream)?;
    store::raw(state, job, "output", &response)?;
    store::save(&state.db, lease, job)?;
    check(&response)?;
    job.state = "output_ready".into();
    store::save(&state.db, lease, job)?;
    settle::downloaded(state, lease, job)
}

/// Results join by custom_id. Accounting omissions do not discard output.
pub(super) fn settle(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    outputs: &[Json],
) -> BatchResult<()> {
    let lines = store::lines(job)?.to_vec();
    let mut seen = BTreeSet::new();
    for output in outputs {
        let native_id = required(output, "custom_id")?;
        let line = lines
            .iter()
            .find(|line| line.get("native_id").and_then(Json::as_str) == Some(native_id))
            .ok_or_else(|| BatchError::from("native output has an unknown custom_id"))?;
        let id = required(line, "id")?;
        if !seen.insert(id.to_string()) {
            return Err("native output repeats a custom_id".to_string().into());
        }
        if !store::unfinished(&state.db, job, id)? {
            continue;
        }
        let result = output
            .get("result")
            .ok_or_else(|| BatchError::from("native result line missing result"))?;
        match result.get("type").and_then(Json::as_str) {
            Some("succeeded") => {
                let message = result
                    .get("message")
                    .ok_or_else(|| BatchError::from("succeeded result missing message"))?;
                settle::settle_line(state, lease, job, line, message)?;
            }
            Some("errored") => queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(
                    id,
                    "native_line_failed",
                    &result.get("error").unwrap_or(result).encode(),
                ),
            )?,
            Some("canceled") => queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(id, "native_line_canceled", "request was canceled upstream"),
            )?,
            Some("expired") => queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(id, "native_line_expired", "request expired upstream"),
            )?,
            other => queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(
                    id,
                    "native_line_failed",
                    &object([
                        ("type", Json::string(other.unwrap_or("unknown"))),
                        ("result", result.clone()),
                    ])
                    .encode(),
                ),
            )?,
        }
    }
    settle::finish_missing(state, lease, job, &seen)?;
    job.state = "finished".into();
    store::save(&state.db, lease, job)
}
