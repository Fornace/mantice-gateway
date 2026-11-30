use super::*;
use std::collections::HashSet;
mod finalize;
mod native;
mod pool;
mod queue;

fn error_line(id: &str, code: &str, message: &str) -> Json {
    object([
        (
            "id",
            Json::string(format!("batch_req_{}", sha256_hex(id.as_bytes()))),
        ),
        ("custom_id", Json::string(id)),
        ("response", Json::Null),
        (
            "error",
            object([
                ("code", Json::string(code)),
                ("message", Json::string(message)),
            ]),
        ),
    ])
}
pub(crate) use queue::blocking_calls;

pub(crate) fn spawn(state: Arc<AppState>) -> Result<thread::JoinHandle<()>, String> {
    let token = secure_random::secret()?;
    thread::Builder::new()
        .name("mantice-batch-worker".into())
        .spawn(move || {
            while !state.shutting_down.load(Ordering::Acquire) {
                if state.generation.background_enabled() {
                    match queue::acquire(&state.db, &token) {
                        Ok(true) => {
                            if let Err(error) = owned(&state, &token) {
                                eprintln!(
                                    "batch worker stopped: {}; outstanding requests retained",
                                    error.message
                                );
                            }
                            if let Err(error) = queue::release(&state.db, &token) {
                                eprintln!("batch lease release failed: {}", error.message);
                            }
                        }
                        Ok(false) => (),
                        Err(error) => eprintln!("batch worker storage error: {}", error.message),
                    }
                }
                thread::sleep(Duration::from_secs(1));
            }
        })
        .map_err(|error| format!("start batch worker: {error}"))
}
fn owned(state: &Arc<AppState>, token: &str) -> BatchResult<()> {
    // Renew even while the old slot is frozen, until its dispatched calls settle.
    // No new calls start after freeze. A crash leaves running rows visibly unknown.
    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        let heartbeat = scope.spawn(|| {
            let mut renewed = Instant::now();
            while !stopped.load(Ordering::Acquire) {
                for _ in 0..50 {
                    if stopped.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                let mut backoff = 1;
                loop {
                    match queue::renew(&state.db, token) {
                        Ok(()) => {
                            renewed = Instant::now();
                            break;
                        }
                        Err(error) => {
                            eprintln!("batch lease renewal failed: {}", error.message);
                            if error.message == "batch worker lease lost"
                                || renewed.elapsed() >= Duration::from_secs(30)
                            {
                                return;
                            }
                        }
                    }
                    for _ in 0..backoff * 10 {
                        if stopped.load(Ordering::Acquire) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                    backoff = (backoff * 2).min(4);
                }
            }
        });
        let mut pool = pool::Pool::new(scope, state, token);
        let result = (|| {
            queue::recover(&state.db, token)?;
            native::progress(state, token)?;
            let mut after = String::new();
            let mut planned = HashSet::new();
            let mut polled = Instant::now();
            while state.generation.background_enabled()
                && !state.shutting_down.load(Ordering::Acquire)
            {
                while pool.complete(false)? {}
                pool.flush_deferred()?;
                if polled.elapsed() >= Duration::from_secs(30) {
                    native::progress(state, token)?;
                    polled = Instant::now();
                }
                // Keep the existing 64-worker ceiling across batches. The stored
                // per-batch limit is enforced by next_batch's available count.
                if pool.active() == 64 {
                    pool.complete(true)?;
                    continue;
                }
                let Some(batch) = queue::next_batch(&state.db, &after)? else {
                    if pool.active() == 0 {
                        break;
                    }
                    pool.complete(true)?;
                    continue;
                };
                after.clone_from(&batch.id);
                if native::wait_until(
                    state,
                    token,
                    &batch.id,
                    batch.prefer_batch,
                    batch.expires_at,
                )? {
                    continue;
                }
                if planned.insert(batch.id.clone()) {
                    native::dispatch(
                        state,
                        token,
                        &batch.id,
                        &batch.owner,
                        &batch.endpoint,
                        batch.prefer_batch,
                        batch.expires_at,
                    )?;
                }
                let capacity = (batch.concurrency as usize).min(64 - pool.active()).min(1);
                for _ in 0..capacity {
                    let Some(call) = queue::claim(state, token, &batch.id, &batch.owner, None)?
                    else {
                        break;
                    };
                    pool.submit(&batch, call)?;
                }
                finalize::settle(&state.db, token, &batch.id, &batch.owner)?;
            }
            Ok(())
        })();
        // Heartbeats continue until every dispatched result is committed, even
        // when a scheduler/storage error stops new claims or the slot freezes.
        let drained = pool.drain();
        if let Err(error) = &drained {
            eprintln!("batch worker drain failed: {}", error.message);
        }
        stopped.store(true, Ordering::Release);
        heartbeat
            .join()
            .map_err(|_| BatchError::from("batch heartbeat panicked".to_string()))?;
        result.and(drained)
    })
}
fn execute(
    state: &Arc<AppState>,
    token: &str,
    batch: &str,
    endpoint: &str,
    prefer: bool,
    expires_at: u64,
    mut call: queue::Call,
) -> BatchResult<Option<native::Deferred>> {
    let _context = context::enter(batch, &call.id, prefer, expires_at);
    if endpoint == "/v1/chat/completions"
        && let Json::Object(body) = &mut call.body
    {
        body.entry("prompt_cache_key".into())
            .or_insert_with(|| Json::string(&call.id));
    }
    let request = HttpRequest {
        method: "POST".into(),
        path: endpoint.into(),
        headers: HashMap::from([
            ("content-type".into(), "application/json".into()),
            ("x-request-id".into(), format!("{batch}/{}", call.id)),
        ]),
        body: call.body.encode().into_bytes(),
    };
    let owner = owner(&call.principal)?;
    if !queue::mark_dispatch(state, token, batch, &call.id)? {
        return Ok(None);
    }
    let _retirement = deployment_retirement::RequestScope::enter();
    let response = inference_entry::handle(state, request, endpoint, call.principal);
    if let Some((candidate, prepared)) = context::take_deferred() {
        return Ok(Some(native::Deferred {
            owner,
            id: call.id,
            body: call.body,
            candidate,
            prepared,
        }));
    }
    let success = (200..300).contains(&response.status);
    let body = match Json::parse(&response.body) {
        Ok(body) => body,
        Err(error) => {
            let original = String::from_utf8_lossy(&response.body);
            return queue::finish(
                &state.db,
                token,
                batch,
                &call.id,
                "failed",
                &error_line(
                    &call.id,
                    "invalid_response",
                    &format!("{error}; original HTTP {}: {original}", response.status),
                ),
            )
            .map(|_| None);
        }
    };
    let request_id = match response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("X-Mantice-Metering"))
    {
        Some((_, receipt)) => Json::parse(receipt.as_bytes())?
            .get("request_id")
            .cloned()
            .ok_or("settlement header missing request_id")?,
        None => Json::Null,
    };
    let result = object([
        (
            "id",
            Json::string(format!(
                "batch_req_{}",
                sha256_hex(format!("{batch}/{}", call.id).as_bytes())
            )),
        ),
        ("custom_id", Json::string(&call.id)),
        (
            "response",
            object([
                ("status_code", Json::number(response.status)),
                ("request_id", request_id),
                (
                    "headers",
                    Json::Object(
                        response
                            .headers
                            .iter()
                            .filter(|(name, _)| {
                                name.eq_ignore_ascii_case("X-Mantice-Metering")
                                    || name.eq_ignore_ascii_case("X-Mantice-Metering-State")
                                    || name.eq_ignore_ascii_case("X-Mantice-Reasoning")
                            })
                            .map(|(name, value)| (name.clone(), Json::string(value)))
                            .collect(),
                    ),
                ),
                ("body", body.clone()),
            ]),
        ),
        ("error", if success { Json::Null } else { body }),
    ]);
    queue::finish(
        &state.db,
        token,
        batch,
        &call.id,
        if success { "completed" } else { "failed" },
        &result,
    )
    .map(|_| None)
}
