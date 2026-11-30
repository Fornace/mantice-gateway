use crate::*;

use super::Binding;

pub(super) struct Target {
    pub config: ProviderConfig,
    pub prepared: PreparedRequest,
}

/// Rebuild only the fixed transport, never the old input or generation request.
/// Current adapter transport overrides are static paths/methods/headers.
pub(super) fn for_candidate(candidate: &Candidate, model: &str) -> Result<Target, String> {
    let config = candidate
        .provider
        .config
        .read()
        .expect("provider config lock")
        .clone();
    let body = object([
        ("model", Json::string(model)),
        ("input", Json::string("")),
        ("background", Json::Bool(true)),
        ("stream", Json::Bool(false)),
    ]);
    let mut prepared = prepare_request(
        &config,
        ClientShape::OpenAiResponses,
        model,
        &body,
        false,
        None,
    )?;
    let adapter = provider_adapters::for_model(&candidate.provider, model);
    let api = provider_adapters::upstream_api(&prepared, ClientShape::OpenAiResponses);
    provider_adapters::adapt_request_transport(&mut prepared, &config, &adapter, &api)?;
    prepared.adapter = Some(adapter);
    apply_deployment_headers(&candidate.deployment.config.params, &mut prepared.headers);
    let path = prepared.url.split('?').next().unwrap_or(&prepared.url);
    if !prepared.direct
        || prepared.provider_shape != "openai"
        || prepared.method != "POST"
        || !path.ends_with("/responses")
    {
        return Err("route does not expose native provider-owned Responses jobs".to_string());
    }
    Ok(Target { config, prepared })
}

pub(super) fn fingerprint(prepared: &PreparedRequest) -> String {
    // Header values are hashed, never included in the public locator itself.
    // Preserve ordering and duplicates rather than assuming their semantics.
    sha256_hex(
        object([
            ("url", Json::string(&prepared.url)),
            ("method", Json::string(&prepared.method)),
            (
                "headers",
                Json::Array(
                    prepared
                        .headers
                        .iter()
                        .map(|(name, value)| {
                            Json::Array(vec![
                                Json::string(name.to_ascii_lowercase()),
                                Json::string(value),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
        .encode()
        .as_bytes(),
    )
}

pub(super) fn resolve(state: &AppState, binding: &Binding) -> Result<Target, String> {
    let provider = state
        .providers
        .read()
        .expect("providers lock")
        .iter()
        .find(|provider| {
            let config = provider.config.read().expect("provider config lock");
            config.id == binding.provider_id && config.enabled
        })
        .cloned()
        .ok_or_else(|| "original Responses provider is unavailable".to_string())?;
    let deployment = state
        .deployments
        .read()
        .expect("deployments lock")
        .iter()
        .find(|deployment| {
            deployment.config.id == binding.deployment_id
                && deployment.config.provider_id == binding.provider_id
                && deployment.config.enabled
        })
        .cloned()
        .ok_or_else(|| "original Responses deployment is unavailable".to_string())?;
    let candidate = Candidate {
        provider,
        group: deployment.config.model_group.clone(),
        deployment,
        failover_depth: 0,
        capability_limit: None,
        input_limit: None,
        delivery: DeliveryStrategy::Native,
    };
    let target = for_candidate(&candidate, &binding.upstream_model)?;
    if !constant_time_eq(
        &fingerprint(&target.prepared),
        &binding.transport_fingerprint,
    ) {
        return Err("original Responses transport/account binding has changed".to_string());
    }
    Ok(target)
}

impl Target {
    pub(super) fn resource(mut self, id: &str, cancel: bool, query: &str) -> Self {
        let (path, base_query) = self
            .prepared
            .url
            .split_once('?')
            .map(|(path, query)| (path, Some(query)))
            .unwrap_or((&self.prepared.url, None));
        let mut url = format!(
            "{path}/{}{}",
            url_encode(id),
            if cancel { "/cancel" } else { "" }
        );
        let queries = [base_query.unwrap_or(""), query]
            .into_iter()
            .filter(|query| !query.is_empty())
            .collect::<Vec<_>>()
            .join("&");
        if !queries.is_empty() {
            url.push('?');
            url.push_str(&queries);
        }
        self.prepared.url = url;
        self.prepared.method = if cancel { "POST" } else { "GET" }.to_string();
        self.prepared.body.clear();
        self
    }
}
