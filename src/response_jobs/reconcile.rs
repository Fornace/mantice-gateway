use super::*;

pub(crate) fn spawn(state: Arc<AppState>) -> Result<(), String> {
    if !env_flag("RESPONSES_RECONCILE_ENABLED", true) {
        return Ok(());
    }
    thread::Builder::new()
        .name("mantice-response-recovery".into())
        .spawn(move || {
            let mut last_warning = Instant::now() - Duration::from_secs(60);
            let mut last_maintenance = Instant::now() - Duration::from_secs(60);
            while !state.shutting_down.load(Ordering::Acquire) {
                if state.generation.background_enabled()
                    && last_maintenance.elapsed() >= Duration::from_secs(60)
                {
                    if maintenance::prune(&state.db).is_err() {
                        eprintln!("Responses bookkeeping cleanup deferred; ownership retained");
                    }
                    last_maintenance = Instant::now();
                }
                if state.generation.background_enabled()
                    && let Err(error) = tick(&state)
                    && last_warning.elapsed() >= Duration::from_secs(60)
                {
                    eprintln!("Responses recovery storage error: {error}");
                    last_warning = Instant::now();
                }
                thread::sleep(Duration::from_secs(1));
            }
        })
        .map(|_| ())
        .map_err(|error| format!("start Responses recovery worker: {error}"))
}

fn tick(state: &AppState) -> Result<(), String> {
    // Identity migration/acceptance failure must not erase an observed ID or
    // starve already-owned resource polling. Both branches get a bounded turn.
    let identity_result = observation::tick(&state.db);
    let Some(claim) = poll_queue::claim(&state.db)? else {
        return identity_result;
    };
    let (code, status, next) = poll(state, &claim);
    poll_queue::finish(&state.db, &claim, code, status, next)?;
    identity_result
}

/// One bounded, buffered GET of the authenticated original resource. Never
/// POST, cancel, invoke inference routing, or store the returned output.
fn poll(state: &AppState, claim: &poll_queue::Claim) -> (&'static str, u16, Option<u64>) {
    let retry = || Some(unix_seconds().saturating_add((2_u64 << claim.attempts.min(4)).min(30)));
    if state.shutting_down.load(Ordering::Acquire) || !state.generation.background_enabled() {
        return ("generation_inactive", 0, retry());
    }
    let key = match LocatorKey::load(&state.db) {
        Ok(key) => key,
        Err(_) => return ("ownership_storage_unavailable", 0, retry()),
    };
    // This internal accounting reader may inspect an existing principal-owned
    // locator. It does not grant retrieval access to a revoked/foreign caller.
    let Some(binding) = key.decode(&claim.locator, &ApiPrincipal::Administrator) else {
        return ("invalid_ownership_locator", 0, None);
    };
    if binding.job_id != claim.job_id {
        return ("ownership_identity_mismatch", 0, None);
    }
    let target = match target::resolve(state, &binding) {
        Ok(target) => target.resource(&binding.upstream_id, false, "stream=false"),
        Err(_) => return ("original_target_unavailable", 0, retry()),
    };
    if poll_queue::allowed(&state.db, claim) != Ok(true)
        || state.shutting_down.load(Ordering::Acquire)
        || !state.generation.background_enabled()
    {
        return ("claim_no_longer_active", 0, retry());
    }
    let response = poll_transport::request(
        state,
        &target.prepared,
        target.config.timeout_ms,
        &binding.upstream_id,
    );
    let response = match response {
        Ok(response) => response,
        Err(upstream_http::Error::Transport { .. }) => return ("retrieval_transport", 0, retry()),
        Err(_) => return ("retrieval_contract_limit", 0, None),
    };
    let poll_transport::Received {
        http: response,
        resource,
    } = response;
    let status = response.status;
    if is_content_moderation_refusal(&response.body)
        || resource
            .as_ref()
            .err()
            .is_some_and(|error| error.code == "policy_refusal")
    {
        return ("policy_refusal", status, None);
    }
    // Stored deadlines have one-second resolution. Round the base up so a
    // relative delay never expires early. An invalid header is not evidence
    // that the owned job ended: retain ordinary backoff instead of blocking it.
    let retry_after = response
        .retry_after
        .as_deref()
        .and_then(|value| retry_after_timestamp(value, unix_seconds().saturating_add(1)));
    let retry_response = || {
        retry_after
            .map(|at| at.max(retry().unwrap_or(at)))
            .or_else(retry)
    };
    if !(200..300).contains(&status) {
        if status == 408 || status == 429 || status >= 500 {
            let code = if response.retry_after.is_some() && retry_after.is_none() {
                "invalid_retry_after"
            } else {
                "retrieval_transient"
            };
            return (code, status, retry_response());
        }
        return ("retrieval_rejected", status, None);
    }
    let resource = match resource {
        Ok(value) => value,
        Err(error) => {
            return (
                error.code,
                status,
                if error.blocked {
                    None
                } else {
                    retry_response()
                },
            );
        }
    };
    let resource_id = resource.get("id").and_then(Json::as_str);
    if resource_id.is_some_and(|id| id != binding.upstream_id) {
        // Unlike a malformed temporary reply, a different resource identity is
        // evidence against ownership. Never settle it or retry through it.
        return ("invalid_resource", status, None);
    }
    if resource.get("object").and_then(Json::as_str) != Some("response") || resource_id.is_none() {
        return ("retrieval_invalid_envelope", status, retry_response());
    }
    let known = matches!(
        resource.get("status").and_then(Json::as_str),
        Some("queued" | "in_progress" | "completed" | "failed" | "incomplete" | "cancelled")
    );
    if !known {
        // An unrecognized stage is not proof the accepted operation stopped.
        // Keep polling only its original GET; never bill unknown lifecycle data.
        return ("unknown_resource_status", status, retry_response());
    }
    let reference = context::Reference {
        binding,
        locator: claim.locator.clone(),
    };
    if accounting::observe_claimed(state, &reference, &resource, Some(&claim.token)).is_err() {
        return ("accounting_unavailable", status, retry_response());
    }
    let missing_usage = !matches!(
        resource.get("status").and_then(Json::as_str),
        Some("queued" | "in_progress")
    ) && settlement::explicit_usage(&resource).is_none();
    if missing_usage {
        return (
            "terminal_usage_missing",
            status,
            Some(maintenance::missing_usage_retry(claim.attempts).max(retry_after.unwrap_or(0))),
        );
    }
    ("resource_observed", status, retry_response())
}
