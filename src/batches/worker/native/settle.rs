//! Native output is preserved before parsing. Ledger and line completion commit together.
use super::*;

pub(super) fn downloaded(state: &AppState, lease: &str, job: &mut store::Job) -> BatchResult<()> {
    if job.meta.get("provider_kind").and_then(Json::as_str) == Some("openai") {
        return openai::downloaded(state, lease, job);
    }
    let bytes = files::content(
        &state.db,
        required(&job.meta, "owner")?,
        required(&job.meta, "output_file")?,
    )?;
    let text = std::str::from_utf8(&bytes).map_err(|e| BatchError::from(e.to_string()))?;
    let outputs = text
        .lines()
        .map(|line| Json::parse(line.as_bytes()))
        .collect::<Result<Vec<_>, _>>()?;
    match job.meta.get("provider_kind").and_then(Json::as_str) {
        Some("anthropic") => anthropic::settle(state, lease, job, &outputs),
        Some("openai") => openai::settle(state, lease, job, &outputs),
        Some("bedrock") => bedrock::settle(state, lease, job, &outputs),
        Some("gemini") => rows(state, lease, job, &outputs),
        other => Err(format!("native result provider {other:?} is unknown").into()),
    }
}
pub(super) fn rows(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    outputs: &[Json],
) -> BatchResult<()> {
    if job.meta.get("gemini_embeddings").and_then(Json::as_bool) == Some(true) {
        return gemini_embeddings::settle(state, lease, job, outputs);
    }
    let lines = store::lines(job)?;
    let bindings = lines.to_vec();
    let mut seen = BTreeSet::new();
    for (position, output) in outputs.iter().enumerate() {
        // File responses are documented in input order. Keyed responses bind by key instead.
        let key = output
            .get("key")
            .or_else(|| output.get("metadata").and_then(|m| m.get("key")))
            .and_then(Json::as_str);
        let line = if let Some(key) = key {
            bindings
                .iter()
                .find(|line| line.get("id").and_then(Json::as_str) == Some(key))
                .ok_or_else(|| BatchError::from("native output has an unknown key".to_string()))?
        } else {
            bindings
                .get(position)
                .ok_or("native output has no submitted line binding")?
        };
        let id = required(line, "id")?;
        if !seen.insert(id.to_string()) {
            return Err("native output repeats a key".to_string().into());
        }
        if !store::unfinished(&state.db, job, id)? {
            continue;
        }
        if let Some(error) = output.get("error") {
            queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(id, "native_line_failed", &error.encode()),
            )?;
            continue;
        }
        let response = output.get("response").unwrap_or(output);
        settle_line(state, lease, job, line, response)?;
    }
    finish_missing(state, lease, job, &seen)?;
    job.state = "finished".into();
    store::save(&state.db, lease, job)
}
pub(super) fn finish_missing(
    state: &AppState,
    lease: &str,
    job: &store::Job,
    seen: &BTreeSet<String>,
) -> BatchResult<()> {
    for line in store::lines(job)? {
        let id = required(line, "id")?;
        if !seen.contains(id) && store::unfinished(&state.db, job, id)? {
            queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(
                    id,
                    "native_result_missing",
                    "provider job ended without a result for this request; available output retained",
                ),
            )?;
        }
    }
    Ok(())
}
pub(super) fn settle_line(
    state: &AppState,
    lease: &str,
    job: &store::Job,
    line: &Json,
    upstream: &Json,
) -> BatchResult<()> {
    let id = required(line, "id")?;
    let deployment = deployment_from_json(
        job.meta
            .get("deployment")
            .ok_or("native deployment missing")?,
    )?;
    let model = required(&job.meta, "model")?;
    let requested = required(line.get("body").ok_or("native body missing")?, "model")?;
    let reported_usage = usage_from_json(upstream);
    let wire = line.get("wire").ok_or("native wire missing")?;
    let usage = reported_usage.unwrap_or_else(|| {
        normalized_usage(
            upstream.encode().as_bytes(),
            "application/json",
            estimate_tokens(wire.encode().as_bytes()),
        )
    });
    let prices = deployment.batch_pricing.unwrap_or(TokenPrices {
        input: deployment.input_cost_per_token * 0.5,
        cached_input: deployment.cached_input_cost_per_token * 0.5,
        output: deployment.output_cost_per_token * 0.5,
    });
    let cost = usage_cost(usage, prices.input, prices.cached_input, prices.output);
    let known = reported_usage.is_some()
        || (prices.input == 0.0 && prices.cached_input == 0.0 && prices.output == 0.0);
    let reasoning = line
        .get("reasoning")
        .ok_or("native reasoning binding missing")?
        .clone();
    let body = upstream.encode().into_bytes();
    let mut metadata =
        UsageMetadata::for_response(reasoning.clone(), &body, "application/json", &deployment);
    metadata.batch_id = job.batch.clone();
    metadata.custom_id = id.into();
    metadata.pricing_tier = "batch".into();
    metadata.accounting = object([
        ("record_kind", Json::string("attempt")),
        (
            "charge_status",
            Json::string(if known { "known" } else { "estimated" }),
        ),
        ("charge_usd", Json::number(cost)),
        ("request_id", Json::string(format!("{}/{}", job.batch, id))),
    ]);
    let prepared = bindings::prepared(line, job)?;
    let response = CurlResponse {
        status: 200,
        content_type: "application/json".into(),
        retry_after: None,
        wire: None,
        body,
    };
    let mut normalized = normalize_response(
        state,
        shape(required(&job.meta, "endpoint")?)?,
        false,
        prepared,
        response,
        requested,
    );
    let request_id = format!("{}/{}", job.batch, id);
    let mut body = Json::parse(&normalized.body)?;
    let Json::Object(fields) = &mut body else {
        return Err("normalized native response is not an object"
            .to_string()
            .into());
    };
    fields.insert("mantice_reasoning".into(), reasoning);
    fields.insert(
        "mantice".into(),
        object([
            ("protocol", Json::string(metering::PROTOCOL)),
            ("request_id", Json::string(&request_id)),
            ("deployment_id", Json::string(&deployment.id)),
            ("provider_id", Json::string(&job.provider)),
            ("group", Json::string(&deployment.model_group)),
            ("upstream_model", Json::string(model)),
            ("batch_id", Json::string(&job.batch)),
            ("custom_id", Json::string(id)),
            ("pricing_tier", Json::string("batch")),
            ("cost_usd", Json::number(cost)),
            ("settled", Json::Bool(known)),
            (
                "charge_status",
                Json::string(if known { "known" } else { "estimated" }),
            ),
            (
                "measured_cost_usd",
                Json::number(if known { cost } else { 0.0 }),
            ),
            (
                "usage_basis",
                Json::string(if reported_usage.is_some() {
                    "upstream"
                } else {
                    "estimated"
                }),
            ),
            ("input_tokens", Json::number(usage.input_tokens)),
            (
                "cached_input_tokens",
                Json::number(usage.cached_input_tokens),
            ),
            ("output_tokens", Json::number(usage.output_tokens)),
        ]),
    );
    normalized.body = body.encode().into_bytes();
    let result = object([
        (
            "id",
            Json::string(format!("batch_req_{}", sha256_hex(request_id.as_bytes()))),
        ),
        ("custom_id", Json::string(id)),
        (
            "response",
            object([
                ("status_code", Json::number(normalized.status)),
                ("request_id", Json::string(&request_id)),
                ("body", body.clone()),
            ]),
        ),
        (
            "error",
            if (200..300).contains(&normalized.status) {
                Json::Null
            } else {
                body
            },
        ),
    ]);
    let owner = required(&job.meta, "owner")?;
    let event = UsageEvent {
        token_hash: (owner != "administrator").then(|| owner.into()),
        provider_id: job.provider.clone(),
        deployment_id: deployment.id,
        model: requested.into(),
        status: normalized.status,
        latency_ms: unix_seconds()
            .saturating_sub(
                job.meta
                    .get("submitted_at")
                    .and_then(Json::as_u64)
                    .ok_or("native submission time missing")?,
            )
            .saturating_mul(1000),
        input_tokens: usage.input_tokens,
        cached_input_tokens: usage.cached_input_tokens,
        output_tokens: usage.output_tokens,
        cost_usd: if known { cost } else { 0.0 },
        metadata,
    };
    let mut tokens = state.tokens.write().expect("tokens lock");
    state.db.record_usage_and_charge_with(&event, |c| {
        queue::owns(c, lease).map_err(|error| error.message)?;
        queue::finish_on(
            c,
            &job.batch,
            id,
            if (200..300).contains(&normalized.status) {
                "completed"
            } else {
                "failed"
            },
            &result,
        )
        .map_err(|error| error.message)
    })?;
    if let Some(quota) = tokens.get_mut(owner) {
        quota.tokens_used = quota
            .tokens_used
            .saturating_add(usage.input_tokens.saturating_add(usage.output_tokens));
        quota.spend_usd = round_usd(quota.spend_usd + cost);
    }
    Ok(())
}
