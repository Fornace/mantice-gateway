use crate::*;
pub fn provider_from_json(value: &Json) -> Result<ProviderConfig, String> {
    let required = |key: &str| {
        value
            .get(key)
            .and_then(Json::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("{key} is required"))
    };
    Ok(ProviderConfig {
        id: required("id")?,
        name: value
            .get("name")
            .and_then(Json::as_str)
            .unwrap_or("Custom provider")
            .to_string(),
        kind: required("kind")?,
        protocol: value
            .get("protocol")
            .and_then(Json::as_str)
            .unwrap_or("openai")
            .to_string(),
        base_url: required("base_url")?,
        auth_kind: value
            .get("auth_kind")
            .and_then(Json::as_str)
            .unwrap_or("bearer")
            .to_string(),
        credential: value.get("credential").cloned().unwrap_or(Json::Null),
        plugin_id: match value.get("plugin_id") {
            None | Some(Json::Null) => None,
            Some(Json::String(id)) if crate::plugin_servers::valid_plugin_id(id) => {
                Some(id.clone())
            }
            _ => return Err("invalid plugin_id".into()),
        },
        adapters: value
            .get("adapters")
            .and_then(Json::as_object)
            .cloned()
            .unwrap_or_default(),
        // Zero is unlimited (see timeout_policy): new providers default to no
        // artificial generation deadline; bounded operations keep ceilings.
        timeout_ms: value.get("timeout_ms").and_then(Json::as_u64).unwrap_or(0),
        enabled: value.get("enabled").and_then(Json::as_bool).unwrap_or(true),
        owner: value
            .get("owner")
            .and_then(Json::as_str)
            .filter(|owner| !owner.is_empty())
            .map(str::to_string),
    })
}

pub fn provider_to_json(provider: &ProviderConfig) -> Json {
    let mut value = object([
        ("id", Json::string(&provider.id)),
        ("name", Json::string(&provider.name)),
        ("kind", Json::string(&provider.kind)),
        ("protocol", Json::string(&provider.protocol)),
        ("base_url", Json::string(&provider.base_url)),
        ("auth_kind", Json::string(&provider.auth_kind)),
        ("credential", provider.credential.clone()),
        ("timeout_ms", Json::number(provider.timeout_ms)),
        ("enabled", Json::Bool(provider.enabled)),
    ]);
    if !provider.adapters.is_empty()
        && let Json::Object(fields) = &mut value
    {
        fields.insert(
            "adapters".to_string(),
            Json::Object(provider.adapters.clone()),
        );
    }
    if let Some(plugin_id) = &provider.plugin_id
        && let Json::Object(fields) = &mut value
    {
        fields.insert("plugin_id".into(), Json::string(plugin_id));
    }
    // Omitted while unset so untouched registry payloads stay byte-compatible.
    if let Some(owner) = &provider.owner
        && let Json::Object(fields) = &mut value
    {
        fields.insert("owner".to_string(), Json::string(owner));
    }
    value
}
