//! One cheap buffered HTTP diagnostic request; never calls the inference entry.
use super::*;

pub(super) fn ask(
    state: &AppState,
    failed: &Candidate,
    evidence: &str,
) -> Option<(budget::Permit, String)> {
    let groups = flash_judge_groups(&*state.routing.read().ok()?);
    for group in groups {
        let plan = select_candidates(state, None, &group, ClientShape::OpenAiChat, false, None);
        for candidate in plan.candidates {
            let config = provider_config(&candidate);
            // Initial transport scope is buffered OpenAI-compatible HTTP. No
            // expensive fallback groups, agent bridges, or recursive judge calls.
            if candidate.failover_depth != 0
                || candidate.deployment.config.id == failed.deployment.config.id
                || config.protocol != "openai"
                || config.kind != "openai"
                || candidate.delivery == DeliveryStrategy::StreamToBuffered
            {
                continue;
            }
            let model = effective_upstream_model(&candidate.deployment.config, &group);
            let body = object([
                ("model", Json::string(&model)),
                ("stream", Json::Bool(false)),
                ("max_tokens", Json::number(256)),
                (
                    "messages",
                    Json::Array(vec![
                        object([
                            ("role", Json::string("system")),
                            ("content", Json::string(INSTRUCTION)),
                        ]),
                        object([
                            ("role", Json::string("user")),
                            ("content", Json::string(evidence)),
                        ]),
                    ]),
                ),
            ]);
            // Do not apply arbitrary deployment body overrides: diagnostics have
            // no tools, history, background jobs or operator-enlarged token limit.
            let Ok(prepared) =
                prepare_request(&config, ClientShape::OpenAiChat, &model, &body, false, None)
            else {
                continue;
            };
            if prepared.body.len() > 4_096 {
                continue;
            }
            let deployment = &candidate.deployment.config;
            if !deployment.input_cost_per_token.is_finite()
                || !deployment.output_cost_per_token.is_finite()
                || deployment.input_cost_per_token < 0.0
                || deployment.output_cost_per_token < 0.0
            {
                continue;
            }
            let estimate = prepared.body.len() as f64 * deployment.input_cost_per_token
                + 256.0 * deployment.output_cost_per_token;
            if estimate > 0.005 {
                continue;
            }
            let key = candidate_route_key(&candidate, &model);
            if try_begin_route_attempt(state, &key).is_none() {
                continue;
            }
            let registry = state.routing.read().expect("routing lock");
            if !candidate_enabled(&registry, &candidate, &model) {
                release_route_probe(state, &key);
                eprintln!(
                    "diagnostic candidate disabled before submission: {}",
                    deployment.id
                );
                continue;
            }
            // Only charge the one diagnostic allowance after admission. An
            // unavailable candidate must not hide a healthy cheap alternative.
            let Some(permit) = budget::acquire(estimate) else {
                release_route_probe(state, &key);
                return None;
            };
            begin_provider_request(&candidate.provider);
            begin_deployment_request(&candidate.deployment);
            drop(registry);
            let started = Instant::now();
            let result = curl_request(
                &prepared.method,
                &prepared.url,
                &prepared.headers,
                &prepared.body,
                // Zero (unlimited) still gets the explicit 6s diagnostic ceiling.
                timeout_policy::bounded_ms(config.timeout_ms, 6_000).max(1),
                state.upstream_connect_timeout_ms.clamp(1, 2_000),
                UpstreamHttpLimits::new(16_384),
            );
            let latency = started.elapsed().as_millis() as u64;
            finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
            finish_deployment_request(
                &candidate.deployment,
                RequestHealthOutcome::Neutral,
                latency,
            );
            release_route_probe(state, &key);
            // Failure is negatively cached by the caller, never diagnosed again.
            return Some((
                permit,
                result.ok().and_then(completed_text).unwrap_or_default(),
            ));
        }
    }
    None
}

fn completed_text(response: CurlResponse) -> Option<String> {
    if !(200..300).contains(&response.status) || response.body.len() > 8_192 {
        return None;
    }
    let body = Json::parse(&response.body).ok()?;
    if body.get("error").is_some_and(|value| *value != Json::Null) {
        return None;
    }
    let choices = body.get("choices")?.as_array()?;
    if choices.len() != 1 {
        return None;
    }
    let choice = &choices[0];
    if choice.get("finish_reason")?.as_str()? != "stop" {
        return None;
    }
    let message = choice.get("message")?;
    if message
        .get("refusal")
        .is_some_and(|value| *value != Json::Null)
        || message
            .get("tool_calls")
            .is_some_and(|value| *value != Json::Null)
    {
        return None;
    }
    message.get("content")?.as_str().map(str::to_owned)
}
