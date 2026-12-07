use crate::*;

pub(crate) fn admin_stats(state: &AppState) -> HttpResponse {
    let requests = state.stats.requests.load(Ordering::Relaxed);
    let successes = state.stats.successes.load(Ordering::Relaxed);
    let failures = state.stats.failures.load(Ordering::Relaxed);
    let input_tokens = state.stats.input_tokens.load(Ordering::Relaxed);
    let cached_input_tokens = state.stats.cached_input_tokens.load(Ordering::Relaxed);
    let output_tokens = state.stats.output_tokens.load(Ordering::Relaxed);
    let latency_micros = state.stats.latency_micros.load(Ordering::Relaxed);
    let total_cost_usd = state.db.total_usage_cost().unwrap_or_else(|error| {
        eprintln!("usage cost query failed: {error}");
        0.0
    });
    let fresh_tokens = state.db.load_tokens().ok();
    if let Some(tokens) = fresh_tokens.as_ref() {
        *state.tokens.write().expect("tokens lock") = tokens.clone();
    }
    let tokens = state.tokens.read().expect("tokens lock");
    let token_spend_usd = round_usd(tokens.values().map(|quota| quota.spend_usd).sum());
    let token_budget_usd = round_usd(
        tokens
            .values()
            .filter(|quota| quota.max_budget_usd != 0.0)
            .map(|quota| quota.max_budget_usd)
            .sum(),
    );
    let capped_tokens = tokens
        .values()
        .filter(|quota| quota.max_budget_usd != 0.0)
        .count();
    let provider_requests = state
        .stats
        .provider_requests
        .lock()
        .expect("stats lock")
        .iter()
        .map(|(provider, count)| (provider.clone(), Json::number(*count)))
        .collect();
    let deployment_requests = state
        .stats
        .deployment_requests
        .lock()
        .expect("stats lock")
        .iter()
        .map(|(deployment, count)| (deployment.clone(), Json::number(*count)))
        .collect();
    let group_requests = state
        .stats
        .group_requests
        .lock()
        .expect("stats lock")
        .iter()
        .map(|(group, count)| (group.clone(), Json::number(*count)))
        .collect();
    let failover_groups = state
        .stats
        .failover_groups
        .lock()
        .expect("stats lock")
        .iter()
        .map(|(group, count)| (group.clone(), Json::number(*count)))
        .collect();
    let providers = state.providers.read().expect("providers lock");
    let mut enabled_providers = 0_u64;
    let mut inflight_requests = 0_u64;
    for provider in providers.iter() {
        let config = provider.config.read().expect("provider config lock");
        let health = provider.health.lock().expect("provider health lock");
        if config.enabled {
            enabled_providers += 1;
        }
        inflight_requests += health.inflight;
    }
    let routing = state.routing.read().expect("routing lock");
    let configured_models = routing
        .model_groups
        .iter()
        .filter(|group| group.enabled && group.public)
        .count() as u64
        + routing.aliases.len() as u64;
    HttpResponse::json(
        200,
        object([
            ("build_id", Json::string(&state.build_id)),
            (
                "uptime_seconds",
                Json::number(unix_seconds() - state.stats.started_at),
            ),
            ("requests", Json::number(requests)),
            ("successes", Json::number(successes)),
            ("failures", Json::number(failures)),
            (
                "failovers",
                Json::number(state.stats.failovers.load(Ordering::Relaxed)),
            ),
            ("input_tokens", Json::number(input_tokens)),
            ("cached_input_tokens", Json::number(cached_input_tokens)),
            ("output_tokens", Json::number(output_tokens)),
            ("cost_usd", Json::number(total_cost_usd)),
            (
                "runtime_cost_usd",
                Json::number(
                    state.stats.cost_microusd.load(Ordering::Relaxed) as f64 / 1_000_000.0,
                ),
            ),
            ("token_spend_usd", Json::number(token_spend_usd)),
            ("token_budget_usd", Json::number(token_budget_usd)),
            ("token_count", Json::number(tokens.len())),
            ("capped_tokens", Json::number(capped_tokens)),
            (
                "total_tokens",
                Json::number(input_tokens.saturating_add(output_tokens)),
            ),
            ("latency_micros_total", Json::number(latency_micros)),
            (
                "average_latency_ms",
                Json::number(match latency_micros.checked_div(requests) {
                    Some(avg) => avg / 1_000,
                    None => 0,
                }),
            ),
            (
                "success_rate",
                Json::number(if requests == 0 {
                    0.0
                } else {
                    successes as f64 / requests as f64
                }),
            ),
            ("provider_count", Json::number(providers.len())),
            ("enabled_providers", Json::number(enabled_providers)),
            ("configured_models", Json::number(configured_models)),
            ("inflight_requests", Json::number(inflight_requests)),
            ("provider_requests", Json::Object(provider_requests)),
            ("deployment_requests", Json::Object(deployment_requests)),
            ("group_requests", Json::Object(group_requests)),
            ("failover_groups", Json::Object(failover_groups)),
        ]),
    )
}

pub(crate) fn admin_stats_range(state: &AppState, request: &HttpRequest) -> HttpResponse {
    let query = request_query(request);
    let key = query.get("range").map(String::as_str).unwrap_or("15m");
    let window_seconds = match key {
        "15m" => Some(15 * 60),
        "1h" => Some(60 * 60),
        "6h" => Some(6 * 60 * 60),
        "24h" => Some(24 * 60 * 60),
        "7d" => Some(7 * 24 * 60 * 60),
        "all" => None,
        _ => {
            return HttpResponse::error(400, "range must be one of 15m, 1h, 6h, 24h, 7d, all");
        }
    };
    let to_exclusive = unix_seconds().saturating_add(1);
    let from = window_seconds.map(|seconds| to_exclusive.saturating_sub(seconds));
    let include_tokens = query.get("include_tokens").map(String::as_str) == Some("1");
    match state
        .db
        .usage_stats_range(key, from, to_exclusive, include_tokens)
    {
        Ok(stats) => admin_tokens::private_json(200, stats),
        Err(error) => HttpResponse::error(500, error),
    }
}

pub(crate) fn metrics_response(state: &AppState) -> HttpResponse {
    let requests = state.stats.requests.load(Ordering::Relaxed);
    let (active, quiescing) = state.inference_admission.snapshot();
    let mut body = format!(
        "# TYPE llm_gateway_requests_total counter\nllm_gateway_requests_total {}\n# TYPE llm_gateway_successes_total counter\nllm_gateway_successes_total {}\n# TYPE llm_gateway_failures_total counter\nllm_gateway_failures_total {}\n# TYPE llm_gateway_failovers_total counter\nllm_gateway_failovers_total {}\n# TYPE llm_gateway_input_tokens_total counter\nllm_gateway_input_tokens_total {}\n# TYPE llm_gateway_cached_input_tokens_total counter\nllm_gateway_cached_input_tokens_total {}\n# TYPE llm_gateway_output_tokens_total counter\nllm_gateway_output_tokens_total {}\n# TYPE llm_gateway_inference_active gauge\nllm_gateway_inference_active {}\n# TYPE llm_gateway_inference_quiescing gauge\nllm_gateway_inference_quiescing {}\n# TYPE llm_gateway_average_latency_seconds gauge\nllm_gateway_average_latency_seconds {:.6}\n",
        requests,
        state.stats.successes.load(Ordering::Relaxed),
        state.stats.failures.load(Ordering::Relaxed),
        state.stats.failovers.load(Ordering::Relaxed),
        state.stats.input_tokens.load(Ordering::Relaxed),
        state.stats.cached_input_tokens.load(Ordering::Relaxed),
        state.stats.output_tokens.load(Ordering::Relaxed),
        active,
        usize::from(quiescing),
        if requests == 0 {
            0.0
        } else {
            state.stats.latency_micros.load(Ordering::Relaxed) as f64
                / requests as f64
                / 1_000_000.0
        }
    );
    body.push_str(&state.quota_writer.metrics());
    HttpResponse::text(200, "text/plain; version=0.0.4", body.into_bytes())
}
