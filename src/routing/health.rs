use crate::*;

pub(crate) fn finish_request_health(
    health: &mut ProviderHealth,
    outcome: RequestHealthOutcome,
    latency_micros: u64,
) {
    health.inflight = health.inflight.saturating_sub(1);
    health.ewma_micros = if health.ewma_micros == 0 {
        latency_micros
    } else {
        (health.ewma_micros * 7 + latency_micros) / 8
    };
    match outcome {
        RequestHealthOutcome::Success => {
            health.successes += 1;
            health.failures = 0;
            health.circuit_open_until = 0;
        }
        RequestHealthOutcome::Failure => {
            health.failures += 1;
        }
        RequestHealthOutcome::CapabilityMiss => {}
        RequestHealthOutcome::Neutral => {}
    }
}

pub(crate) fn begin_deployment_request(deployment: &Deployment) {
    deployment
        .health
        .lock()
        .expect("deployment health lock")
        .inflight += 1;
}

pub(crate) fn finish_deployment_request(
    deployment: &Deployment,
    outcome: RequestHealthOutcome,
    latency_micros: u64,
) {
    let mut health = deployment.health.lock().expect("deployment health lock");
    finish_request_health(&mut health, outcome, latency_micros);
}

pub(crate) fn retryable_upstream_status(status: u16) -> bool {
    matches!(
        status,
        401 | 402 | 403 | 404 | 408 | 409 | 425 | 429 | 500..=599
    )
}

/// Unclassified route-specific 4xx failures may fail over while candidates remain.
/// A provider's byte cap is not evidence that another route cannot accept it.
///
/// This gateway translates the request body per route — adapters, flattening,
/// transcript mode and per-deployment params all differ — so one route's
/// complaint about the shape it received says nothing about the shape the next
/// route will receive. Treating it as terminal is what let an unclassified
/// modality rejection end a request at candidate 1 while nine candidates,
/// including a vision-capable one, went untried.
///
/// The default is deliberately the reliable one rather than the cheap one: a
/// genuinely malformed request now costs a few wasted attempts before the same
/// answer, and forgetting to classify a provider quirk costs latency instead of
/// availability. See docs/gateway-reliability-invariant.md.
pub(crate) fn route_shape_rejection(status: u16) -> bool {
    // RFC9110: an unfamiliar 4xx has 400-class semantics. Each route shapes its
    // own upstream request, so 415/422 (or a provider-specific 4xx) cannot prove
    // that the next route is incompatible. Keep authentication, capacity and
    // retry statuses on their existing paths, and legal restrictions terminal.
    (400..500).contains(&status)
        && !retryable_upstream_status(status)
        && !matches!(status, 407 | 451)
}

pub(crate) fn shared_route_failure_status(status: u16) -> bool {
    matches!(status, 401 | 402 | 403 | 408 | 429 | 500..=599)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_success(
    state: &AppState,
    provider: &str,
    deployment: &str,
    group: &str,
    model: &str,
    token_hash: Option<String>,
    status: u16,
    elapsed: Duration,
    input_tokens: u64,
    cached_input_tokens: u64,
    output_tokens: u64,
    cost_usd: f64,
    metadata: UsageMetadata,
) -> bool {
    state.stats.successes.fetch_add(1, Ordering::Relaxed);
    state
        .stats
        .latency_micros
        .fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
    state
        .stats
        .input_tokens
        .fetch_add(input_tokens, Ordering::Relaxed);
    state
        .stats
        .cached_input_tokens
        .fetch_add(cached_input_tokens, Ordering::Relaxed);
    state
        .stats
        .output_tokens
        .fetch_add(output_tokens, Ordering::Relaxed);
    state.stats.cost_microusd.fetch_add(
        (cost_usd * 1_000_000.0).round().max(0.0) as u64,
        Ordering::Relaxed,
    );
    *state
        .stats
        .provider_requests
        .lock()
        .expect("stats lock")
        .entry(provider.to_string())
        .or_default() += 1;
    *state
        .stats
        .deployment_requests
        .lock()
        .expect("stats lock")
        .entry(deployment.to_string())
        .or_default() += 1;
    *state
        .stats
        .group_requests
        .lock()
        .expect("stats lock")
        .entry(group.to_string())
        .or_default() += 1;
    let usage = UsageEvent {
        token_hash,
        provider_id: provider.to_string(),
        deployment_id: deployment.to_string(),
        model: model.to_string(),
        status,
        latency_ms: elapsed.as_millis() as u64,
        input_tokens,
        cached_input_tokens,
        output_tokens,
        cost_usd,
        metadata,
    };
    persist_usage(state, &usage)
}

fn persist_usage(state: &AppState, usage: &UsageEvent) -> bool {
    if let Some(token_hash) = usage.token_hash.as_deref() {
        let mut tokens = state.tokens.write().expect("tokens lock");
        match state.db.record_usage_and_charge(usage) {
            Ok(()) => {
                if let Some(quota) = tokens.get_mut(token_hash) {
                    quota.tokens_used = quota
                        .tokens_used
                        .saturating_add(usage.input_tokens.saturating_add(usage.output_tokens));
                    quota.spend_usd = round_usd(quota.spend_usd + usage.cost_usd);
                }
                true
            }
            Err(error) => {
                eprintln!("usage accounting failed: {error}");
                false
            }
        }
    } else {
        match state.db.record_usage(usage) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("usage accounting failed: {error}");
                false
            }
        }
    }
}

/// Preserve failure status while committing its known metered charge.
pub(crate) fn record_failed_charge(state: &AppState, usage: UsageEvent) -> bool {
    state.stats.failures.fetch_add(1, Ordering::Relaxed);
    state
        .stats
        .latency_micros
        .fetch_add(usage.latency_ms * 1000, Ordering::Relaxed);
    state.stats.cost_microusd.fetch_add(
        (usage.cost_usd * 1_000_000.0).round() as u64,
        Ordering::Relaxed,
    );
    persist_usage(state, &usage)
}

pub(crate) fn record_failure(
    state: &AppState,
    provider: &str,
    model: &str,
    token_hash: Option<String>,
    status: u16,
    elapsed: Duration,
    input_tokens: u64,
) {
    state.stats.failures.fetch_add(1, Ordering::Relaxed);
    state
        .stats
        .latency_micros
        .fetch_add(elapsed.as_micros() as u64, Ordering::Relaxed);
    let _ = state.db.record_usage(&UsageEvent {
        token_hash,
        provider_id: provider.to_string(),
        deployment_id: String::new(),
        model: model.to_string(),
        status,
        latency_ms: elapsed.as_millis() as u64,
        input_tokens,
        cached_input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
        metadata: UsageMetadata::default(),
    });
}

pub(crate) fn begin_provider_request(provider: &Provider) {
    provider
        .health
        .lock()
        .expect("provider health lock")
        .inflight += 1;
}

pub(crate) fn finish_provider_request(
    provider: &Provider,
    outcome: RequestHealthOutcome,
    latency_micros: u64,
) {
    let mut health = provider.health.lock().expect("provider health lock");
    finish_request_health(&mut health, outcome, latency_micros);
}
