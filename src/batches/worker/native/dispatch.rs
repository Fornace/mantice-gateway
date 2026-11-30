use super::*;

#[allow(clippy::too_many_arguments)]
pub(in crate::batches::worker) fn dispatch(
    state: &Arc<AppState>,
    lease: &str,
    batch: &str,
    owner: &str,
    endpoint: &str,
    prefer: bool,
    expires_at: u64,
) -> BatchResult<()> {
    if !prefer || shape(endpoint).is_err() {
        return Ok(());
    }
    // Plan before claiming. Only native models drain into provider-sized groups;
    // inline records remain pending until a call worker has capacity.
    let mut calls = Vec::new();
    let mut selected = BTreeMap::<String, Candidate>::new();
    for model in queue::pending_models(&state.db, batch)? {
        let _scope = context::enter(batch, "", true, expires_at);
        let mut plan = select_candidates(state, Some(batch), &model, shape(endpoint)?, false, None);
        context::rank(&mut plan);
        if let Some(candidate) = plan.candidates.first().filter(|c| context::native_route(c)) {
            selected.insert(model.clone(), candidate.clone());
            while let Some(call) = queue::claim(state, lease, batch, owner, Some(&model))? {
                calls.push(call);
            }
        }
    }
    let mut groups = BTreeMap::<String, (Candidate, String, Vec<Json>)>::new();
    for call in calls {
        let _scope = context::enter(batch, &call.id, true, expires_at);
        let model = required(&call.body, "model")?;
        let candidate = selected
            .get(model)
            .ok_or("native claim lost route plan")?
            .clone();
        let upstream = effective_upstream_model(&candidate.deployment.config, model);
        let config = candidate
            .provider
            .config
            .read()
            .expect("provider config lock")
            .clone();
        let prepared = match inference::prepare::prepare_json_request(
            &config,
            &candidate,
            shape(endpoint)?,
            &upstream,
            &call.body,
            false,
            Some(&call.id),
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                queue::finish(
                    &state.db,
                    lease,
                    batch,
                    &call.id,
                    "failed",
                    &error_line(&call.id, "native_preparation_failed", &error),
                )?;
                continue;
            }
        };
        let wire = Json::parse(&prepared.body)?;
        let provider_endpoint = if prepared.url.ends_with("/chat/completions") {
            "/v1/chat/completions".to_string()
        } else {
            format!("/v1/{}", prepared.url.rsplit('/').next().unwrap_or(""))
        };
        let reasoning = reasoning_receipt(
            Some(&call.body),
            &candidate.deployment.config.params,
            &candidate.deployment.config.provider_id,
            &upstream,
            &prepared,
            &candidate.deployment.config.id,
        );
        let adapter_definition = bindings::adapter_definition(&config, &upstream);
        let key = format!(
            "{}/{}/{}",
            candidate.deployment.config.id, upstream, provider_endpoint
        );
        groups
            .entry(key)
            .or_insert_with(|| (candidate, upstream, Vec::new()))
            .2
            .push(object([
                ("id", Json::string(&call.id)),
                ("body", call.body),
                ("wire", wire),
                ("provider_shape", Json::string(&prepared.provider_shape)),
                ("direct", Json::Bool(prepared.direct)),
                ("prepared_url", Json::string(&prepared.url)),
                (
                    "legacy_completion_chat_adapter",
                    Json::Bool(prepared.legacy_completion_chat_adapter),
                ),
                ("adapter_definition", adapter_definition),
                (
                    "gemini_reasoning_adapter",
                    Json::Bool(config.kind == "gemini" && prepared.provider_shape == "openai"),
                ),
                ("endpoint", Json::string(&provider_endpoint)),
                ("reasoning", reasoning),
            ]));
    }
    for (_, (candidate, model, lines)) in groups {
        submit(
            state, lease, batch, owner, endpoint, expires_at, candidate, model, lines,
        )?;
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
pub(super) fn submit(
    state: &AppState,
    lease: &str,
    batch: &str,
    owner: &str,
    endpoint: &str,
    expires_at: u64,
    candidate: Candidate,
    model: String,
    lines: Vec<Json>,
) -> BatchResult<()> {
    let kind = context::native_kind(&candidate)
        .ok_or("selected native batch provider has no implemented protocol")?;
    let lines = if kind == "anthropic" {
        anthropic::bind_native_ids(lines)?
    } else {
        lines
    };
    let mut job = store::Job {
        id: resource_id("native")?,
        batch: batch.into(),
        provider: candidate.deployment.config.provider_id.clone(),
        upstream: String::new(),
        state: "preparing".into(),
        meta: object([
            ("owner", Json::string(owner)),
            ("endpoint", Json::string(endpoint)),
            ("model", Json::string(&model)),
            (
                "deployment",
                deployment_to_json(&candidate.deployment.config),
            ),
            ("provider_kind", Json::string(kind)),
            ("lines", Json::Array(lines)),
            ("poll_after", Json::number(0)),
            ("submitted_at", Json::number(unix_seconds())),
            ("expires_at", Json::number(expires_at)),
        ]),
    };
    store::create(state, lease, &job, &candidate.deployment.config.id)?;
    let preparation = match kind {
        "anthropic" => anthropic::prepare_and_submit(state, lease, &mut job, &candidate),
        "gemini" => gemini::prepare_and_submit(state, lease, &mut job, &candidate, &model),
        "openai" => openai::prepare_and_submit(state, lease, &mut job, &candidate),
        "bedrock" => bedrock::prepare_and_submit(state, lease, &mut job, &candidate),
        _ => Err(format!("native batch provider {kind} is unknown").into()),
    };
    if let Err(error) = preparation {
        let code = if job.state == "submitting" {
            "unknown_submission"
        } else {
            "native_prepare_failed"
        };
        store::fail(state, lease, &mut job, code, &error.message)?;
    }
    Ok(())
}

pub(in crate::batches::worker) fn wait_until(
    state: &AppState,
    lease: &str,
    batch: &str,
    prefer: bool,
    expires_at: u64,
) -> BatchResult<bool> {
    if !prefer || expires_at <= unix_seconds() {
        return Ok(false);
    }
    let c = state.db.connect()?;
    let mut row = c.prepare("SELECT i.custom_id,i.request_json,b.endpoint FROM call_batch_items i JOIN call_batches b ON b.batch_id=i.batch_id WHERE i.batch_id=? AND i.state='pending' AND b.status='in_progress' ORDER BY i.position LIMIT 1")?;
    row.bind_text(1, batch)?;
    if row.step()? != SQLITE_ROW {
        return Ok(false);
    }
    let id = row.text(0);
    let body = Json::parse(row.text(1).as_bytes())?;
    let endpoint = row.text(2);
    drop(row);
    let shape = match endpoint.as_str() {
        "/v1/chat/completions" => ClientShape::OpenAiChat,
        "/v1/responses" => ClientShape::OpenAiResponses,
        "/v1/embeddings" => ClientShape::Embeddings,
        "/v1/systemone" => ClientShape::SystemOne,
        _ => return Err(invalid("batch endpoint unsupported")),
    };
    let _scope = context::enter(batch, &id, true, expires_at);
    let mut plan = select_candidates(
        state,
        Some(&id),
        required(&body, "model")?,
        shape,
        false,
        Some(&body),
    );
    context::rank(&mut plan);
    let Some(candidate) = plan.candidates.first() else {
        return Ok(false);
    };
    if context::plans(&candidate.deployment.config) || context::native_route(candidate) {
        return Ok(false);
    }
    let Some(hours) = &candidate.deployment.config.idle_hours else {
        return Ok(false);
    };
    let next = hours.next_at(unix_seconds());
    if next <= unix_seconds() || next >= expires_at {
        return Ok(false);
    }
    c.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    queue::owns(&c, lease)?;
    let mut update = c.prepare(
        "UPDATE call_batches SET dispatch_after=? WHERE batch_id=? AND status='in_progress'",
    )?;
    update.bind_i64(1, next as i64)?;
    update.bind_text(2, batch)?;
    update.done()?;
    drop(update);
    changed(&c)?;
    c.exec("COMMIT")?;
    Ok(true)
}
