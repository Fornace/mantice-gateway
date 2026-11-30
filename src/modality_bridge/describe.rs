//! One bounded buffered call that turns a content part into text.
//!
//! Modeled on `inference::error_classifier`: it builds its own minimal request,
//! never re-enters the inference entry point, keeps route health neutral, and
//! is bounded by cost and time. A describer failure is not an incident — the
//! caller falls back to the honest refusal.
use super::*;

/// Deliberately short. The describer is a capable model being asked to do the
/// obvious thing; telling it how to write would only narrow what it reports.
const INSTRUCTION: &str = "Describe this content completely and factually for a \
model that cannot perceive it. Transcribe any text verbatim.";

const MAX_OUTPUT_TOKENS: u64 = 1_024;

/// Rewrite one part into the shape a buffered OpenAI chat route accepts.
/// Responses spells image input `input_image`; Chat spells it `image_url`.
fn as_chat_part(part: &Json) -> Option<Json> {
    let kind = part.get("type").and_then(Json::as_str)?;
    if kind == "image_url" || kind == "input_audio" {
        return Some(part.clone());
    }
    let url = nested_url(part)?;
    kind.contains("image").then(|| {
        object([
            ("type", Json::string("image_url")),
            ("image_url", object([("url", Json::string(url))])),
        ])
    })
}

fn describer_body(model: &str, part: &Json) -> Option<Json> {
    Some(object([
        ("model", Json::string(model)),
        ("stream", Json::Bool(false)),
        ("max_tokens", Json::number(MAX_OUTPUT_TOKENS)),
        (
            "messages",
            Json::Array(vec![object([
                ("role", Json::string("user")),
                (
                    "content",
                    Json::Array(vec![
                        object([
                            ("type", Json::string("text")),
                            ("text", Json::string(INSTRUCTION)),
                        ]),
                        as_chat_part(part)?,
                    ]),
                ),
            ])]),
        ),
    ]))
}

/// Ask one group to describe one part. `None` for every reason: no eligible
/// route, over budget, transport failure, or an answer that is not a clean
/// completion. The caller treats them all the same way.
pub(super) fn once(state: &AppState, group: &str, part: &Json) -> Option<(String, String)> {
    let plan = select_candidates(state, None, group, ClientShape::OpenAiChat, false, None);
    for candidate in plan.candidates {
        let config = crate::inference::provider_config(&candidate);
        // Buffered OpenAI-compatible transport only: no agent bridges, no
        // fallback groups, no recursive describer calls.
        if candidate.failover_depth != 0
            || config.protocol != "openai"
            || config.kind != "openai"
            || candidate.delivery == DeliveryStrategy::StreamToBuffered
        {
            continue;
        }
        let model = effective_upstream_model(&candidate.deployment.config, group);
        let body = describer_body(&model, part)?;
        // No deployment param overrides: a description has no tools, no
        // history, no background job and no operator-enlarged token budget.
        let Ok(prepared) =
            prepare_request(&config, ClientShape::OpenAiChat, &model, &body, false, None)
        else {
            continue;
        };
        let deployment = &candidate.deployment.config;
        let costs = [
            deployment.input_cost_per_token,
            deployment.output_cost_per_token,
        ];
        if costs.iter().any(|cost| !cost.is_finite() || *cost < 0.0) {
            continue;
        }
        let estimate = prepared.body.len() as f64 * costs[0] + MAX_OUTPUT_TOKENS as f64 * costs[1];
        if estimate > budget::MAX_CALL_COST {
            continue;
        }
        let key = candidate_route_key(&candidate, &model);
        if try_begin_route_attempt(state, &key).is_none() {
            continue;
        }
        let Some(_permit) = budget::acquire(estimate) else {
            release_route_probe(state, &key);
            return None;
        };
        begin_provider_request(&candidate.provider);
        begin_deployment_request(&candidate.deployment);
        let started = Instant::now();
        let result = curl_request(
            &prepared.method,
            &prepared.url,
            &prepared.headers,
            &prepared.body,
            timeout_policy::bounded_ms(config.timeout_ms, 30_000).max(1),
            state.upstream_connect_timeout_ms.clamp(1, 2_000),
            UpstreamHttpLimits::new(16_384),
        );
        let latency = started.elapsed().as_millis() as u64;
        // Neutral: a describer call is the gateway's own errand, and its
        // outcome must not move the health of a route the client chose.
        finish_provider_request(&candidate.provider, RequestHealthOutcome::Neutral, latency);
        finish_deployment_request(
            &candidate.deployment,
            RequestHealthOutcome::Neutral,
            latency,
        );
        release_route_probe(state, &key);
        return result
            .ok()
            .and_then(completed_text)
            .map(|text| (model, text));
    }
    None
}

fn completed_text(response: CurlResponse) -> Option<String> {
    if !(200..300).contains(&response.status) {
        return None;
    }
    let body = Json::parse(&response.body).ok()?;
    if body.get("error").is_some_and(|value| *value != Json::Null) {
        return None;
    }
    let choice = body.get("choices")?.as_array()?.first()?.clone();
    let message = choice.get("message")?;
    if message
        .get("refusal")
        .is_some_and(|value| *value != Json::Null)
    {
        return None;
    }
    let text = message.get("content")?.as_str()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}
