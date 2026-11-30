//! AWS Bedrock Converse batch jobs. Wire bodies remain production-prepared Converse requests.
//! Contracts: docs.aws.amazon.com/bedrock/latest/{APIReference/API_CreateModelInvocationJob,
//! userguide/batch-inference-data,userguide/batch-inference-results}.html
use super::*;
mod client;
mod output;
mod s3;
mod xml;
use client::Client;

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
    // Missing infrastructure fails before any write; no alternate synchronous path.
    let role = client::setting(&config, "batch_role_arn")?;
    let input_prefix = s3::Location::parse(&client::setting(&config, "batch_input_s3_uri")?)?;
    let output_prefix = s3::Location::parse(&client::setting(&config, "batch_output_s3_uri")?)?;
    let identity = sha256_hex(job.id.as_bytes());
    let name = format!("mantice-{}", &identity[..48]);
    let input = input_prefix.child(&format!("{identity}/input.jsonl"));
    let output = output_prefix.child(&format!("{identity}/"));
    let mut lines = store::lines(job)?.to_vec();
    if lines.is_empty() {
        return Err("Bedrock batch has no frozen records".into());
    }
    let mut seen = BTreeSet::new();
    let mut bytes = Vec::new();
    for line in &mut lines {
        let native_id = sha256_hex(required(line, "id")?.as_bytes());
        if !seen.insert(native_id.clone()) {
            return Err("Bedrock recordId collision in frozen records".into());
        }
        let wire = line
            .get("wire")
            .ok_or("Bedrock frozen Converse body missing")?
            .clone();
        if !matches!(wire, Json::Object(_))
            || wire.get("messages").and_then(Json::as_array).is_none()
            || line.get("provider_shape").and_then(Json::as_str) != Some("bedrock")
        {
            return Err("Bedrock batch requires production-prepared Converse records".into());
        }
        bytes.extend_from_slice(
            object([("recordId", Json::string(&native_id)), ("modelInput", wire)])
                .encode()
                .as_bytes(),
        );
        bytes.push(b'\n');
        let Json::Object(fields) = line else {
            return Err("Bedrock line is not an object".into());
        };
        fields.insert("native_id".into(), Json::string(native_id));
    }
    job.set("lines", Json::Array(lines))?;
    job.set("bedrock_region", Json::string(&client.region))?;
    job.set("bedrock_control_base", Json::string(&client.control))?;
    job.set("bedrock_s3_base", Json::string(&client.s3))?;
    job.set("input_s3_uri", Json::string(input.uri()))?;
    job.set("output_s3_uri", Json::string(output.uri()))?;
    job.set("client_request_token", Json::string(&identity))?;
    job.set("model_invocation_type", Json::string("Converse"))?;
    let mut request = object([
        ("jobName", Json::string(name)),
        ("clientRequestToken", Json::string(identity)),
        ("roleArn", Json::string(role)),
        ("modelId", Json::string(required(&job.meta, "model")?)),
        ("modelInvocationType", Json::string("Converse")),
        (
            "inputDataConfig",
            object([(
                "s3InputDataConfig",
                object([
                    ("s3Uri", Json::string(input.uri())),
                    ("s3InputFormat", Json::string("JSONL")),
                ]),
            )]),
        ),
        (
            "outputDataConfig",
            object([(
                "s3OutputDataConfig",
                object([("s3Uri", Json::string(output.uri()))]),
            )]),
        ),
    ]);
    if let Some(hours) = timeout_hours(&state.db, &job.batch)? {
        let Json::Object(fields) = &mut request else {
            unreachable!()
        };
        fields.insert("timeoutDurationInHours".into(), Json::number(hours));
    }
    let file = format!("file_{}_input", job.id);
    files::save(
        &state.db,
        required(&job.meta, "owner")?,
        &file,
        "bedrock-input.jsonl",
        "batch_upstream",
        &bytes,
    )?;
    job.set("input_file", Json::string(file))?;
    job.set("submission_request", request.clone())?;
    store::save(&state.db, lease, job)?;
    let response = client.put(&input, &bytes)?;
    store::raw(state, job, "input_upload", &response)?;
    store::save(&state.db, lease, job)?;
    client::check(&response)?;
    // Input PUT is not billable inference. Only Create enters unknown-submission semantics.
    job.state = "submitting".into();
    job.set("submitted_at", Json::number(unix_seconds()))?;
    store::save(&state.db, lease, job)?;
    let response = client.control("POST", "/model-invocation-job", request.encode().as_bytes())?;
    store::raw(state, job, "submission", &response)?;
    store::save(&state.db, lease, job)?;
    if (400..500).contains(&response.status) {
        // An explicit AWS rejection is different from a lost response to a billable POST.
        job.state = "rejected".into();
        store::save(&state.db, lease, job)?;
    }
    client::check(&response)?;
    let value = Json::parse(&response.body)?;
    let arn = required(&value, "jobArn")?;
    job.upstream = arn.into();
    job.state = "in_progress".into();
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(30)),
    )?;
    store::save(&state.db, lease, job)
}

pub(super) fn progress(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    config: &ProviderConfig,
) -> BatchResult<()> {
    let client = Client::for_job(config, job)?;
    let path = format!("/model-invocation-job/{}", url_encode(&job.upstream));
    let response = client.control("GET", &path, &[])?;
    store::raw(state, job, "poll", &response)?;
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(30)),
    )?;
    store::save(&state.db, lease, job)?;
    client::check(&response)?;
    let value = Json::parse(&response.body)?;
    // AWS resolves short model IDs to canonical model/profile ARNs. The exact
    // job ARN and echoed idempotency token bind this response to our submission.
    if required(&value, "jobArn")? != job.upstream
        || required(&value, "clientRequestToken")? != required(&job.meta, "client_request_token")?
        || required(&value, "modelInvocationType")? != "Converse"
    {
        return Err("Bedrock GetModelInvocationJob identity does not match frozen job".into());
    }
    let status = required(&value, "status")?.to_string();
    let terminal = matches!(
        status.as_str(),
        "Completed" | "PartiallyCompleted" | "Failed" | "Stopped" | "Expired"
    );
    if !terminal
        && !matches!(
            status.as_str(),
            "Submitted" | "Validating" | "Scheduled" | "InProgress" | "Stopping"
        )
    {
        return Err(format!("Bedrock returned unknown job status {status}").into());
    }
    job.set("operation", value)?;
    job.set("bedrock_status", Json::string(&status))?;
    store::save(&state.db, lease, job)?;
    if terminal {
        return output::download(state, lease, job, &client);
    }
    if store::stopping(&state.db, job)? && job.state != "cancelling" && status != "Stopping" {
        job.state = "cancelling".into();
        store::save(&state.db, lease, job)?;
        let response = client.control("POST", &format!("{path}/stop"), &[])?;
        store::raw(state, job, "cancel", &response)?;
        store::save(&state.db, lease, job)?;
        client::check(&response)?;
    }
    Ok(())
}

fn timeout_hours(db: &Database, batch: &str) -> BatchResult<Option<u64>> {
    let connection = db.connect()?;
    let mut row =
        connection.prepare("SELECT config_json,expires_at FROM call_batches WHERE batch_id=?")?;
    row.bind_text(1, batch)?;
    if row.step()? != SQLITE_ROW {
        return Err(missing());
    }
    if row.integer(1) <= unix_seconds() as i64 {
        return Err("Bedrock batch expired before native submission".into());
    }
    let config = Json::parse(row.text(0).as_bytes())?;
    let hours = required(&config, "completion_window")?
        .strip_suffix('h')
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or("Bedrock batch completion_window is not an hour duration")?;
    // AWS supports exactly 24..168 hours. Other gateway windows stay locally
    // enforced via StopModelInvocationJob; never clamp them into invented AWS limits.
    Ok((24..=168).contains(&hours).then_some(hours))
}

pub(super) fn settle(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    outputs: &[Json],
) -> BatchResult<()> {
    output::settle(state, lease, job, outputs)
}
