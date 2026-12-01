use crate::*;

mod deployments;
pub use deployments::*;

pub(crate) fn model_group_from_json(value: &Json) -> Result<ModelGroup, String> {
    Ok(ModelGroup {
        name: required_json_string(value, "name")?,
        mode: value
            .get("mode")
            .and_then(Json::as_str)
            .unwrap_or("chat")
            .to_string(),
        enabled: value.get("enabled").and_then(Json::as_bool).unwrap_or(true),
        public: value.get("public").and_then(Json::as_bool).unwrap_or(true),
        auto_optimize: value
            .get("auto_optimize")
            .and_then(Json::as_bool)
            .unwrap_or(false),
    })
}

pub(crate) fn model_group_to_json(group: &ModelGroup) -> Json {
    object([
        ("name", Json::string(&group.name)),
        ("mode", Json::string(&group.mode)),
        ("enabled", Json::Bool(group.enabled)),
        ("public", Json::Bool(group.public)),
        ("auto_optimize", Json::Bool(group.auto_optimize)),
    ])
}

pub(crate) fn routing_registry_from_json(value: &Json) -> Result<RoutingRegistry, String> {
    let parse_rows = |key: &str| {
        value
            .get(key)
            .and_then(Json::as_array)
            .ok_or_else(|| format!("{key} must be an array"))
    };
    let providers = parse_rows("providers")?
        .iter()
        .map(provider_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    let deployments = parse_rows("deployments")?
        .iter()
        .map(deployment_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    let group_values = value
        .get("model_groups")
        .or_else(|| value.get("groups"))
        .and_then(Json::as_array)
        .ok_or_else(|| "model_groups must be an array".to_string())?;
    let model_groups = group_values
        .iter()
        .map(model_group_from_json)
        .collect::<Result<Vec<_>, _>>()?;
    let aliases = value
        .get("aliases")
        .and_then(Json::as_object)
        .ok_or_else(|| "aliases must be an object".to_string())?
        .iter()
        .map(|(alias, target)| {
            target
                .as_str()
                .map(|target| (alias.clone(), target.to_string()))
                .ok_or_else(|| format!("alias {alias} target must be a string"))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let fallbacks = value
        .get("fallbacks")
        .and_then(Json::as_object)
        .ok_or_else(|| "fallbacks must be an object".to_string())?
        .iter()
        .map(|(source, targets)| {
            let targets = targets
                .as_array()
                .ok_or_else(|| format!("fallback {source} must be an array"))?
                .iter()
                .map(|target| {
                    target
                        .as_str()
                        .map(str::to_string)
                        .ok_or_else(|| format!("fallback {source} target must be a string"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((source.clone(), targets))
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    let registry = RoutingRegistry {
        providers,
        deployments,
        model_groups,
        aliases,
        fallbacks,
    };
    // Admin reset restores managed credentials before semantic validation.
    Ok(registry)
}

pub(crate) fn routing_registry_to_json(registry: &RoutingRegistry) -> Json {
    Json::Object(BTreeMap::from([
        (
            "providers".to_string(),
            Json::Array(registry.providers.iter().map(provider_to_json).collect()),
        ),
        (
            "deployments".to_string(),
            Json::Array(
                registry
                    .deployments
                    .iter()
                    .map(deployment_to_json)
                    .collect(),
            ),
        ),
        (
            "model_groups".to_string(),
            Json::Array(
                registry
                    .model_groups
                    .iter()
                    .map(model_group_to_json)
                    .collect(),
            ),
        ),
        (
            "aliases".to_string(),
            Json::Object(
                registry
                    .aliases
                    .iter()
                    .map(|(alias, target)| (alias.clone(), Json::string(target)))
                    .collect(),
            ),
        ),
        (
            "fallbacks".to_string(),
            Json::Object(
                registry
                    .fallbacks
                    .iter()
                    .map(|(source, targets)| {
                        (
                            source.clone(),
                            Json::Array(targets.iter().map(Json::string).collect()),
                        )
                    })
                    .collect(),
            ),
        ),
    ]))
}

pub fn routing_revision(registry: &RoutingRegistry) -> String {
    let mut canonical = registry.clone();
    // Credentials are deliberately excluded. The background OAuth refresh
    // rewrites provider tokens on its own schedule, and while those bytes were
    // hashed here every rotation invented a routing change: a console edit that
    // straddled one came back 409 "routing changed while you were editing" and
    // the operator's change was thrown away, and session_recovery discarded
    // every sticky routing preference at the same cadence. A revision describes
    // routing shape, which is the only thing two editors can actually conflict
    // over; secrets rotating underneath it are not an edit.
    for provider in &mut canonical.providers {
        provider.credential = plugin::active_plugin()
            .redact_credential(provider)
            .unwrap_or(Json::Null);
        // Owner labels are attribution metadata with the same property.
        provider.owner = None;
    }
    canonical
        .providers
        .sort_by(|left, right| left.id.cmp(&right.id));
    canonical
        .deployments
        .sort_by(|left, right| left.id.cmp(&right.id));
    canonical
        .model_groups
        .sort_by(|left, right| left.name.cmp(&right.name));
    sha256_hex(routing_registry_to_json(&canonical).encode().as_bytes())
}

pub(crate) fn routing_registry_response(registry: &RoutingRegistry) -> Json {
    let mut response = routing_registry_to_json(registry);
    if let Json::Object(object) = &mut response {
        if let Some(Json::Array(providers)) = object.get_mut("providers") {
            for (provider, config) in providers.iter_mut().zip(&registry.providers) {
                if let Json::Object(fields) = provider {
                    if let Some(public) = plugin::active_plugin().redact_credential(config) {
                        fields.insert("credential".into(), public);
                    } else {
                        fields.remove("credential");
                    }
                }
            }
        }
        object.insert(
            "revision".to_string(),
            Json::string(routing_revision(registry)),
        );
    }
    response
}

pub(crate) fn preserve_registry_credentials(
    proposed: &mut RoutingRegistry,
    current: &RoutingRegistry,
) {
    for provider in &mut proposed.providers {
        if let Some(existing) = current
            .providers
            .iter()
            .find(|existing| existing.id == provider.id)
        {
            provider.credential = existing.credential.clone();
            // Old registry clients may omit the owner. Never detach credentials.
            if provider.plugin_id.is_none() {
                provider.plugin_id.clone_from(&existing.plugin_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(credential: Json) -> ProviderConfig {
        ProviderConfig {
            plugin_id: None,
            owner: None,
            id: "openai-sub".to_string(),
            name: "OpenAI subscription".to_string(),
            kind: "openai".to_string(),
            protocol: "openai".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            auth_kind: "oauth2_refresh".to_string(),
            credential,
            adapters: BTreeMap::new(),
            timeout_ms: 0,
            enabled: true,
        }
    }

    fn registry(credential: Json) -> RoutingRegistry {
        RoutingRegistry {
            providers: vec![provider(credential)],
            deployments: vec![DeploymentConfig {
                id: "d1".to_string(),
                provider_id: "openai-sub".to_string(),
                model_group: "reasoning".to_string(),
                upstream_model: "gpt-5".to_string(),
                priority: 0,
                weight: 1,
                enabled: true,
                input_cost_per_token: 0.0,
                cached_input_cost_per_token: 0.0,
                output_cost_per_token: 0.0,
                batch_pricing: None,
                idle_hours: None,
                params: Json::Object(Json::object()),
            }],
            model_groups: Vec::new(),
            aliases: BTreeMap::new(),
            fallbacks: BTreeMap::new(),
        }
    }

    fn token(access: &str, expires_at: u64) -> Json {
        object([
            ("access_token", Json::string(access)),
            ("refresh_token", Json::string("r-1")),
            ("expires_at", Json::number(expires_at)),
        ])
    }

    #[test]
    fn background_token_rotation_keeps_the_revision() {
        assert_eq!(
            routing_revision(&registry(token("a-1", 1_000))),
            routing_revision(&registry(token("a-2", 4_600))),
            "an OAuth refresh must not read as a routing change to an open editor",
        );
    }

    #[test]
    fn routing_changes_still_rotate_the_revision() {
        let before = registry(token("a-1", 1_000));
        let mut after = before.clone();
        after.deployments[0].weight = 2;
        assert_ne!(
            routing_revision(&before),
            routing_revision(&after),
            "a real routing edit must still rotate the revision",
        );
    }

    #[test]
    fn owner_relabeling_keeps_the_revision_and_round_trips() {
        let before = registry(token("a-1", 1_000));
        let mut after = before.clone();
        after.providers[0].owner = Some("usr_luca".to_string());
        assert_eq!(
            routing_revision(&before),
            routing_revision(&after),
            "an attribution relabel must not read as a routing change to an open editor",
        );
        let encoded = provider_to_json(&after.providers[0]);
        assert_eq!(
            encoded.get("owner").and_then(Json::as_str),
            Some("usr_luca")
        );
        let decoded = provider_from_json(&encoded).expect("owner round-trips");
        assert_eq!(decoded.owner.as_deref(), Some("usr_luca"));
        let unlabeled = provider_to_json(&before.providers[0]);
        assert!(unlabeled.get("owner").is_none());
        assert!(
            provider_from_json(&unlabeled)
                .expect("parses")
                .owner
                .is_none()
        );
    }
}
