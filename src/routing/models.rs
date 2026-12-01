use crate::*;

/// Capability ceiling a model group can serve, derived from its deployments'
/// resolved model cards. We take the max across all enabled deployments: the
/// group can handle a prompt up to the largest-window route (via failover), so
/// that ceiling is the right value to advertise to clients. Fields with an
/// unknown (0) value are omitted rather than advertised as a misleading zero.
pub(crate) fn group_capability_fields(
    routing: &RoutingRegistry,
    group: &str,
) -> Vec<(&'static str, Json)> {
    let mut context_window: u64 = 0;
    let mut max_output: u64 = 0;
    for deployment in &routing.deployments {
        if !deployment.enabled || deployment.model_group != group {
            continue;
        }
        let card = effective_model_card(&deployment.params, &deployment.upstream_model);
        if let Some(input) = card_limit(&card, "max_input_tokens") {
            context_window = context_window.max(input);
        }
        let output = card_limit(&card, "max_output_tokens");
        if let Some(output) = output {
            max_output = max_output.max(output);
        }
    }
    let mut fields = Vec::new();
    if context_window > 0 {
        fields.push(("context_window", Json::number(context_window)));
    }
    if max_output > 0 {
        fields.push(("max_output_tokens", Json::number(max_output)));
    }
    fields
}

/// The honest right-now window: the largest input limit across the group's
/// enabled routes whose circuit is currently closed. Structured clients use
/// it to compact at the real edge during partial outages; omitted when every
/// route is quarantined so clients fall back to the full `context_window`.
/// Unlike the ceiling above it can flap with breaker state, which is exactly
/// why it is a separate field rather than the advertised window itself.
pub(crate) fn effective_context_window_fields(
    state: &AppState,
    routing: &RoutingRegistry,
    group: &str,
) -> Vec<(&'static str, Json)> {
    let now = unix_seconds();
    let circuits = state.route_circuits.lock().expect("route circuits lock");
    let mut effective: Option<u64> = None;
    for deployment in &routing.deployments {
        if !deployment.enabled || deployment.model_group != group {
            continue;
        }
        let key = (
            deployment.provider_id.clone(),
            deployment.upstream_model.clone(),
        );
        if let Some(circuit) = circuits.get(&key)
            && (circuit.open_until > now || circuit.probe_inflight)
        {
            continue;
        }
        let card = effective_model_card(&deployment.params, &deployment.upstream_model);
        if let Some(input) = card_limit(&card, "max_input_tokens")
            && effective.is_none_or(|current| input > current)
        {
            effective = Some(input);
        }
    }
    effective
        .map(|window| vec![("effective_context_window", Json::number(window))])
        .unwrap_or_default()
}

/// True when at least one enabled deployment of the group carries a card
/// limit, i.e. this gateway can honestly describe the group's capacity.
/// Used to keep undescribable chat groups out of the public catalog: a
/// chat row with no authoritative limits is either an orphaned route (dead
/// upstream) or a model nobody has carded, and advertising it forces every
/// strict client to skip the row loudly or guess a window. Non-chat rows
/// keep their table-derived modalities and stay advertised without limits.
fn group_has_describable_limits(routing: &RoutingRegistry, group: &str) -> bool {
    routing.deployments.iter().any(|deployment| {
        if !deployment.enabled || deployment.model_group != group {
            return false;
        }
        let card = effective_model_card(&deployment.params, &deployment.upstream_model);
        card_limit(&card, "max_input_tokens")
            .or_else(|| card_limit(&card, "max_output_tokens"))
            .is_some()
    })
}

pub(crate) fn list_models(state: &AppState) -> HttpResponse {
    let routing = state.routing.read().expect("routing lock");
    let public_groups = routing
        .model_groups
        .iter()
        .filter(|group| group.enabled && group.public && !group.name.ends_with("/*"))
        .filter(|group| {
            !group.mode.eq_ignore_ascii_case("chat")
                || group_has_describable_limits(&routing, &group.name)
        })
        .map(|group| group.name.clone())
        .collect::<BTreeSet<_>>();
    // id -> (owned_by label, group used to resolve capability fields)
    let mut models = public_groups
        .iter()
        .map(|name| (name.clone(), ("routing".to_string(), name.clone())))
        .collect::<BTreeMap<_, _>>();
    for (alias, target) in &routing.aliases {
        if public_groups.contains(target) {
            models.insert(alias.clone(), (format!("alias:{target}"), target.clone()));
        }
    }
    let data = models
        .into_iter()
        .map(|(id, (provider, group))| {
            let group_config = routing
                .model_groups
                .iter()
                .find(|entry| entry.name == group);
            let mut fields = vec![
                ("id", Json::string(id)),
                ("object", Json::string("model")),
                ("created", Json::number(0)),
                ("owned_by", Json::string(provider)),
            ];
            if let Some(group_config) = group_config {
                fields.extend(capability_fields(state, &routing, group_config));
            }
            fields.push(("metering", metering::catalog(&routing, &group)));
            fields.push(("reasoning", reasoning_catalog(&routing, &group)));
            fields.extend(group_capability_fields(&routing, &group));
            fields.extend(effective_context_window_fields(state, &routing, &group));
            object(fields)
        })
        .collect();
    HttpResponse::json(
        200,
        object([
            ("object", Json::string("list")),
            ("data", Json::Array(data)),
            ("catalog_generated_at", Json::number(catalog_generated_at())),
        ]),
    )
}

pub(crate) fn token_allows_model(
    state: &AppState,
    token_hash: &str,
    requested_model: &str,
) -> bool {
    let token_quota = state
        .tokens
        .read()
        .expect("tokens lock")
        .get(token_hash)
        .cloned();
    let Some(quota) = token_quota else {
        return false;
    };
    let token_allowed = quota.allowed_models.is_empty()
        || quota
            .allowed_models
            .iter()
            .any(|model| model == requested_model);
    if !token_allowed {
        return false;
    }
    match state.db.get_user_group_id(&quota.user_id) {
        Ok(None) => true,
        Ok(Some(group_id)) => match state.db.get_group(&group_id) {
            Ok(Some(group)) if group.allowed_models.is_empty() => true,
            Ok(Some(group)) => group
                .allowed_models
                .iter()
                .any(|model| model == requested_model),
            Ok(None) | Err(_) => false,
        },
        Err(_) => false,
    }
}

pub(crate) fn model_group_mode(state: &AppState, model_group: &str) -> Option<String> {
    state
        .routing
        .read()
        .expect("routing lock")
        .model_groups
        .iter()
        .find(|group| group.name == model_group && group.enabled)
        .map(|group| group.mode.to_ascii_lowercase())
}

pub(crate) fn provider_supports_shape(config: &ProviderConfig, shape: ClientShape) -> bool {
    if let Some(supported) = plugin::active_plugin().provider_supports_shape(config, shape) {
        return supported;
    }
    if plugin_servers::external_account(config) {
        return false;
    }
    match shape {
        ClientShape::AudioSpeech => {
            config.protocol == "openai" || matches!(config.kind.as_str(), "elevenlabs" | "cartesia")
        }
        ClientShape::AudioTranscription => config.protocol == "openai",
        ClientShape::ImageEdit => config.protocol == "openai" || config.protocol == "gemini",
        ClientShape::ImageGeneration => config.protocol == "openai" || config.kind == "gemini",
        ClientShape::VideoGeneration => config.protocol == "openai",
        ClientShape::MediaTask => config.protocol == "openai" && config.kind == "fal",
        // System One is a question protocol, not a chat surface: only a provider
        // whose adapter declares the System One transport can answer it. The
        // declaration is the provider's own statement of which API it speaks,
        // so a chat provider is never selected for a question set.
        ClientShape::SystemOne => declares_systemone_api(config),
        ClientShape::Embeddings => {
            config.protocol == "openai" || config.kind == "gemini" || config.kind == "bedrock"
        }
        _ => !matches!(config.kind.as_str(), "elevenlabs" | "cartesia"),
    }
}

/// True when any adapter on this provider declares a System One transport. The
/// declaration is what makes the provider able to answer `POST /v1/systemone`;
/// guessing from the provider kind would send questions to a chat endpoint.
fn declares_systemone_api(config: &ProviderConfig) -> bool {
    config.adapters.values().any(|adapter| {
        adapter
            .get("request")
            .and_then(|request| request.get("transport"))
            .and_then(|transport| transport.get("systemone"))
            .is_some()
    })
}

pub(crate) fn effective_upstream_model(
    deployment: &DeploymentConfig,
    requested_model: &str,
) -> String {
    if deployment.upstream_model == "*" {
        requested_model
            .split_once('/')
            .map(|(_, model)| model)
            .unwrap_or(requested_model)
            .to_string()
    } else {
        deployment.upstream_model.clone()
    }
}
