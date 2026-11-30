//! Native Anthropic passthrough preparation: the original client body on an
//! anthropic-kind route, with gateway fields stripped and injection
//! restricted to Anthropic-valid keys.

use super::*;

/// Deployment keys that are valid to inject into a native Anthropic body
/// (F5). Everything else in the deployment params speaks OpenAI shapes.
const NATIVE_ANTHROPIC_PARAM_KEYS: [&str; 7] = [
    "stream",
    "max_tokens",
    "temperature",
    "top_p",
    "stop_sequences",
    "system",
    "thinking",
];

/// Prepare a native Anthropic body (original client JSON) for an
/// anthropic-kind candidate: direct /v1/messages semantics, gateway-internal
/// fields stripped, deployment injection restricted to Anthropic-valid keys
/// (F4/F5), output cap clamped, and client anthropic-beta headers merged
/// into one comma-joined header with the credential's own beta (F10).
pub(super) fn prepare_native_anthropic(
    candidate: &Candidate,
    config: &ProviderConfig,
    model: &str,
    native: &Json,
    client_anthropic_beta: Option<&str>,
) -> Result<PreparedRequest, String> {
    let mut body = native.clone();
    if let Json::Object(fields) = &mut body {
        fields.remove("require_metering");
        fields.remove("max_cost_usd");
        for key in NATIVE_ANTHROPIC_PARAM_KEYS {
            if let Some(value) = candidate.deployment.config.params.get(key) {
                fields.insert(key.to_string(), value.clone());
            }
        }
        // A1 keeps the upstream buffered; A2 relays when the client asked to
        // stream and the route delivers natively (checked by the caller).
        let relay = native.get("stream").and_then(Json::as_bool) == Some(true);
        fields.insert("stream".to_string(), Json::Bool(relay));
    }
    if let Some(limit) = candidate.capability_limit {
        clamp_output_tokens(&mut body, limit);
    }
    strip_unsupported_sampling(&mut body, &candidate.deployment.config.params, model);
    let mut prepared = prepare_request(config, ClientShape::Anthropic, model, &body, false, None)?;
    if let Some(client_beta) = client_anthropic_beta {
        merge_anthropic_beta(&mut prepared.headers, client_beta);
    }
    prepared.adapter = Some(provider_adapters::for_model(&candidate.provider, model));
    Ok(prepared)
}

fn push_beta(values: &mut Vec<String>, value: &str) {
    for part in value.split(',') {
        let part = part.trim();
        if !part.is_empty() && !values.iter().any(|seen| seen == part) {
            values.push(part.to_string());
        }
    }
}

/// Merge client anthropic-beta values with the credential's beta (for
/// example the OAuth `oauth-2025-04-20`) into ONE comma-joined header.
fn merge_anthropic_beta(headers: &mut Vec<(String, String)>, client_beta: &str) {
    let mut values: Vec<String> = Vec::new();
    headers.retain(|(name, value)| {
        if name.eq_ignore_ascii_case("anthropic-beta") {
            push_beta(&mut values, value);
            false
        } else {
            true
        }
    });
    push_beta(&mut values, client_beta);
    if !values.is_empty() {
        headers.push(("anthropic-beta".to_string(), values.join(",")));
    }
}
