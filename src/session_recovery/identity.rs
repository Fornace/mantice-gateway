//! Identity of one cache destination, independent of route ordering.
use crate::*;

pub(super) fn destination(candidate: &Candidate, requested_model: &str) -> String {
    sha256_hex(
        object([
            ("group", Json::string(&candidate.group)),
            ("deployment", Json::string(&candidate.deployment.config.id)),
            (
                "provider",
                Json::string(&candidate.deployment.config.provider_id),
            ),
            (
                "model",
                Json::string(effective_upstream_model(
                    &candidate.deployment.config,
                    requested_model,
                )),
            ),
        ])
        .encode()
        .as_bytes(),
    )
}

pub(crate) fn configuration(
    provider: &ProviderConfig,
    deployment: &DeploymentConfig,
    model: &str,
) -> String {
    let mut params = deployment.params.clone();
    if let Json::Object(fields) = &mut params {
        fields.remove("routing_metadata");
    }
    let model_key = model_basename(model);
    let adapter = provider.adapters.get(model).or_else(|| {
        provider
            .adapters
            .iter()
            .find_map(|(key, value)| (model_basename(key) == model_key).then_some(value))
    });
    // Proven OAuth namespaces survive ordinary token rotation. Without one,
    // credential changes conservatively invalidate warmth, including refresh.
    let account = if let Some(identity) = plugin::active_plugin().session_identity(provider) {
        identity
    } else if provider.auth_kind == "oauth2_refresh" {
        let fields: BTreeMap<String, Json> = [
            "anthropic_account_id",
            "anthropic_org_id",
            "client_id",
            "token_url",
        ]
        .into_iter()
        .filter_map(|key| {
            provider
                .credential
                .get(key)
                .map(|value| (key.into(), value.clone()))
        })
        .collect();
        if ["anthropic_account_id", "anthropic_org_id"]
            .iter()
            .any(|key| {
                fields
                    .get(*key)
                    .and_then(Json::as_str)
                    .is_some_and(|v| !v.is_empty())
            })
        {
            Json::Object(fields)
        } else {
            provider.credential.clone()
        }
    } else {
        provider.credential.clone()
    };
    let mut environment = BTreeMap::new();
    if let Some(fields) = provider.credential.as_object() {
        for (key, value) in fields.iter().filter(|(key, _)| key.ends_with("_env")) {
            if let Some(name) = value.as_str() {
                environment.insert(
                    key.clone(),
                    env::var(name).map(Json::string).unwrap_or(Json::Null),
                );
            }
        }
    }
    if let Some(name) = provider.base_url.strip_prefix("env:") {
        environment.insert(
            "base_url".into(),
            env::var(name).map(Json::string).unwrap_or(Json::Null),
        );
    }
    sha256_hex(
        object([
            ("version", Json::string("session-cache-destination-v1")),
            ("environment", Json::Object(environment)),
            ("kind", Json::string(&provider.kind)),
            ("protocol", Json::string(&provider.protocol)),
            ("base_url", Json::string(&provider.base_url)),
            ("auth_kind", Json::string(&provider.auth_kind)),
            ("account", account),
            ("model", Json::string(model)),
            ("params", params),
            ("adapter", adapter.cloned().unwrap_or(Json::Null)),
        ])
        .encode()
        .as_bytes(),
    )
}
