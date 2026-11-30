use super::*;

/// Keep every provider object and its listing before interpreting any records.
/// A job-specific configured prefix avoids guessing Bedrock's nested output layout.
pub(super) fn download(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    client: &Client,
) -> BatchResult<()> {
    let location = s3::Location::parse(required(&job.meta, "output_s3_uri")?)?;
    let mut token = None;
    let mut tokens = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let mut objects = Vec::new();
    loop {
        let response = client.list(&location, token.as_deref())?;
        let suffix = format!(
            "output_list_{}",
            sha256_hex(token.as_deref().unwrap_or("").as_bytes())
        );
        store::raw(state, job, &suffix, &response)?;
        store::save(&state.db, lease, job)?;
        client::check(&response)?;
        let page = xml::listing(&response.body)?;
        if page.bucket != location.bucket || page.prefix != location.key {
            return Err("Bedrock S3 listing does not match frozen output location".into());
        }
        for object in page.objects {
            if !object.key.starts_with(&location.key) || !keys.insert(object.key.clone()) {
                return Err(
                    "Bedrock S3 listing repeats a key or escapes frozen output prefix".into(),
                );
            }
            objects.push(object);
        }
        token = page.next;
        let Some(next) = token.as_ref() else { break };
        if !tokens.insert(next.clone()) {
            return Err("Bedrock S3 listing repeats a continuation token".into());
        }
    }
    let listing = objects
        .iter()
        .map(|entry| {
            object([
                ("key", Json::string(&entry.key)),
                ("bytes", Json::number(entry.size)),
            ])
        })
        .collect();
    job.set("output_objects", Json::Array(listing))?;
    store::save(&state.db, lease, job)?;
    let mut bytes = Vec::new();
    let mut manifest = None;
    for object in objects {
        // S3 console folder markers are not result files. They remain in the saved listing.
        if object.size == 0 && object.key.ends_with('/') {
            continue;
        }
        let source = s3::Location {
            bucket: location.bucket.clone(),
            key: object.key.clone(),
        };
        let response = client.get(&source)?;
        let suffix = format!("output_object_{}", sha256_hex(object.key.as_bytes()));
        store::raw(state, job, &suffix, &response)?;
        store::save(&state.db, lease, job)?;
        client::check(&response)?;
        if response.body.len() as u64 != object.size {
            return Err(
                format!("Bedrock S3 object changed after listing: {}", source.uri()).into(),
            );
        }
        if object.key.ends_with("/manifest.json.out") {
            if manifest.is_some() {
                return Err("Bedrock output contains multiple manifests".into());
            }
            let value = Json::parse(&response.body)?;
            if !matches!(value, Json::Object(_)) {
                return Err("Bedrock output manifest is not an object".into());
            }
            job.set("output_manifest", value.clone())?;
            manifest = Some(value);
            store::save(&state.db, lease, job)?;
        } else if object.key.ends_with(".jsonl.out") {
            bytes
                .try_reserve(response.body.len().saturating_add(1))
                .map_err(|error| BatchError::from(error.to_string()))?;
            bytes.extend_from_slice(&response.body);
            if !bytes.is_empty() && !bytes.ends_with(b"\n") {
                bytes.push(b'\n');
            }
        } else {
            eprintln!(
                "Bedrock retained supplementary output object {}",
                source.uri()
            );
            let mut supplementary = job
                .meta
                .get("supplementary_output_objects")
                .and_then(Json::as_array)
                .map(<[Json]>::to_vec)
                .unwrap_or_default();
            supplementary.push(Json::string(source.uri()));
            job.set("supplementary_output_objects", Json::Array(supplementary))?;
            store::save(&state.db, lease, job)?;
        }
    }
    let file = format!("file_{}_output_{}", job.id, sha256_hex(&bytes));
    files::save(
        &state.db,
        required(&job.meta, "owner")?,
        &file,
        "bedrock-output.jsonl",
        "batch_upstream",
        &bytes,
    )?;
    job.set("output_file", Json::string(file))?;
    // Cancellation/validation failure can produce no manifest. Retain absence explicitly.
    job.set("output_manifest_present", Json::Bool(manifest.is_some()))?;
    job.state = "output_ready".into();
    store::save(&state.db, lease, job)?;
    // Shared download parser calls this adapter's keyed settlement after restart too.
    super::super::settle::downloaded(state, lease, job)
}

pub(super) fn settle(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    outputs: &[Json],
) -> BatchResult<()> {
    let status = required(&job.meta, "bedrock_status")?.to_string();
    if !matches!(
        status.as_str(),
        "Completed" | "PartiallyCompleted" | "Failed" | "Stopped" | "Expired"
    ) {
        return Err("Bedrock settlement requires a persisted terminal job status".into());
    }
    if job.upstream.is_empty() {
        return Err("Bedrock settlement lost upstream job identity".into());
    }
    let lines = store::lines(job)?.to_vec();
    let mut bindings = BTreeMap::new();
    for line in &lines {
        let native = required(line, "native_id")?;
        if bindings.insert(native, line).is_some() {
            return Err("Bedrock frozen inputs repeat recordId".into());
        }
    }
    let mut seen = BTreeSet::new();
    // Validate the entire original result set before committing any line.
    for output in outputs {
        let native = required(output, "recordId")?;
        bindings
            .get(native)
            .ok_or("Bedrock output has an unknown recordId")?;
        if !seen.insert(native.to_string()) {
            return Err("Bedrock output repeats recordId".into());
        }
        let result = output
            .get("modelOutput")
            .filter(|value| !matches!(value, Json::Null));
        let error = output
            .get("error")
            .filter(|value| !matches!(value, Json::Null));
        if result.is_some() == error.is_some() {
            return Err("Bedrock output must contain exactly one modelOutput or error".into());
        }
        if let Some(result) = result {
            if !matches!(result, Json::Object(_)) {
                return Err("Bedrock modelOutput is not an object".into());
            }
        }
    }
    for output in outputs {
        let line = bindings[required(output, "recordId")?];
        let id = required(line, "id")?;
        if !store::unfinished(&state.db, job, id)? {
            continue;
        }
        if let Some(error) = output
            .get("error")
            .filter(|value| !matches!(value, Json::Null))
        {
            queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(id, "native_line_failed", &error.encode()),
            )?;
        } else {
            let result = output
                .get("modelOutput")
                .ok_or("Bedrock modelOutput missing")?;
            super::super::settle::settle_line(state, lease, job, line, result)?;
        }
    }
    let code = match status.as_str() {
        "Stopped" => "native_line_canceled",
        "Expired" => "native_line_expired",
        "Failed" => "native_batch_failed",
        _ => "native_result_missing",
    };
    let detail = object([
        ("jobArn", Json::string(&job.upstream)),
        ("status", Json::string(status)),
        (
            "message",
            job.meta
                .get("operation")
                .and_then(|operation| operation.get("message"))
                .cloned()
                .unwrap_or(Json::Null),
        ),
    ])
    .encode();
    for line in &lines {
        let id = required(line, "id")?;
        if !seen.contains(required(line, "native_id")?) && store::unfinished(&state.db, job, id)? {
            queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(id, code, &detail),
            )?;
        }
    }
    job.state = "finished".into();
    store::save(&state.db, lease, job)
}
