use super::*;

pub(super) fn observe(
    state: &AppState,
    reference: &context::Reference,
    resource: &Json,
) -> Result<(), String> {
    observe_claimed(state, reference, resource, None)
}

pub(super) fn observe_claimed(
    state: &AppState,
    reference: &context::Reference,
    resource: &Json,
    lease: Option<&str>,
) -> Result<(), String> {
    // Use the same tokens->database lock order as foreground accounting.
    let mut tokens = state.tokens.write().expect("tokens lock");
    let Some(settled) = ledger::observe(&state.db, reference, resource, lease)? else {
        return Ok(());
    };
    let usage = settled.usage;
    if let Some(quota) = usage
        .token_hash
        .as_deref()
        .and_then(|hash| tokens.get_mut(hash))
        && let Some(balance) = settled.balance
    {
        quota.tokens_used = balance.tokens;
        quota.spend_usd = balance.spend;
    }
    drop(tokens);
    // Process-local displays are best effort. The SQLite settlement is the
    // authority across restarts and overlapping gateway generations.
    if usage.status == 200 {
        state.stats.successes.fetch_add(1, Ordering::Relaxed);
    } else {
        state.stats.failures.fetch_add(1, Ordering::Relaxed);
    }
    state
        .stats
        .input_tokens
        .fetch_add(usage.input_tokens, Ordering::Relaxed);
    state
        .stats
        .output_tokens
        .fetch_add(usage.output_tokens, Ordering::Relaxed);
    state
        .stats
        .latency_micros
        .fetch_add(usage.latency_ms.saturating_mul(1000), Ordering::Relaxed);
    state.stats.cost_microusd.fetch_add(
        (usage.cost_usd * 1_000_000.0).round() as u64,
        Ordering::Relaxed,
    );
    *state
        .stats
        .provider_requests
        .lock()
        .expect("stats lock")
        .entry(usage.provider_id)
        .or_default() += 1;
    *state
        .stats
        .deployment_requests
        .lock()
        .expect("stats lock")
        .entry(usage.deployment_id)
        .or_default() += 1;
    *state
        .stats
        .group_requests
        .lock()
        .expect("stats lock")
        .entry(settled.route_group)
        .or_default() += 1;
    Ok(())
}
