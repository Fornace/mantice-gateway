//! Publication-time coverage audit for public heterogeneous chat groups.

use crate::*;

#[derive(Clone, Copy)]
struct Profile {
    shape: ClientShape,
    tools: bool,
    vision: bool,
}

pub(crate) fn validate_public_profiles(registry: &RoutingRegistry) -> Result<(), String> {
    // Delivery is bridged in both directions for every protocol, so one
    // profile per API shape covers streaming and buffered clients alike.
    for group in abstract_chat_groups(registry) {
        for shape in [ClientShape::OpenAiChat, ClientShape::OpenAiResponses] {
            let profile = Profile {
                shape,
                tools: false,
                vision: false,
            };
            if matching_routes(registry, &group.name, profile).is_empty() {
                return Err(format!(
                    "public group {} lacks a {} request profile",
                    group.name,
                    shape_name(shape),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn public_profile_report(registry: &RoutingRegistry) -> Json {
    Json::Array(
        abstract_chat_groups(registry)
            .into_iter()
            .flat_map(|group| {
                [ClientShape::OpenAiChat, ClientShape::OpenAiResponses]
                    .into_iter()
                    .flat_map(move |shape| {
                        [false, true].into_iter().flat_map(move |stream| {
                            [false, true].into_iter().flat_map(move |tools| {
                                [false, true].into_iter().map(move |vision| {
                                    (group.name.clone(), shape, stream, tools, vision)
                                })
                            })
                        })
                    })
            })
            .map(|(group, shape, stream, tools, vision)| {
                let routes = matching_routes(
                    registry,
                    &group,
                    Profile {
                        shape,
                        tools,
                        vision,
                    },
                );
                let max_input = routes
                    .iter()
                    .filter_map(|deployment| {
                        let model =
                            effective_model_card(&deployment.params, &deployment.upstream_model);
                        card_limit(&model, "max_input_tokens")
                    })
                    .max();
                let context_tiers = routes
                    .iter()
                    .filter_map(|deployment| {
                        let model =
                            effective_model_card(&deployment.params, &deployment.upstream_model);
                        card_limit(&model, "max_input_tokens")
                    })
                    .collect::<BTreeSet<_>>();
                object([
                    ("group", Json::string(group)),
                    ("api", Json::string(shape_name(shape))),
                    (
                        "delivery",
                        Json::string(if stream { "streaming" } else { "buffered" }),
                    ),
                    ("tools", Json::Bool(tools)),
                    ("vision", Json::Bool(vision)),
                    ("routes", Json::number(routes.len() as u64)),
                    (
                        "max_input_tokens",
                        max_input.map(Json::number).unwrap_or(Json::Null),
                    ),
                    (
                        "context_tiers",
                        Json::Array(context_tiers.into_iter().map(Json::number).collect()),
                    ),
                ])
            })
            .collect(),
    )
}

fn abstract_chat_groups(registry: &RoutingRegistry) -> Vec<&ModelGroup> {
    registry
        .model_groups
        .iter()
        .filter(|group| group.enabled && group.public && group.mode.eq_ignore_ascii_case("chat"))
        .filter(|group| {
            group_routes(registry, &group.name).len() > 1
                || registry
                    .aliases
                    .values()
                    .any(|target| target == &group.name)
                || registry.fallbacks.contains_key(&group.name)
        })
        .collect()
}

fn group_routes<'a>(registry: &'a RoutingRegistry, group: &str) -> Vec<&'a DeploymentConfig> {
    routing_group_chain(registry, group)
        .into_iter()
        .flat_map(|(name, _)| {
            registry
                .deployments
                .iter()
                .filter(move |deployment| deployment.enabled && deployment.model_group == name)
        })
        .collect()
}

fn matching_routes<'a>(
    registry: &'a RoutingRegistry,
    group: &str,
    profile: Profile,
) -> Vec<&'a DeploymentConfig> {
    group_routes(registry, group)
        .into_iter()
        .filter(|deployment| route_matches(registry, deployment, profile))
        .collect()
}

fn route_matches(
    registry: &RoutingRegistry,
    deployment: &DeploymentConfig,
    profile: Profile,
) -> bool {
    let Some(provider) = registry
        .providers
        .iter()
        .find(|provider| provider.enabled && provider.id == deployment.provider_id)
    else {
        return false;
    };
    if !provider_supports_shape(provider, profile.shape) {
        return false;
    }
    let adapter = provider_adapters::for_config(provider, &deployment.upstream_model);
    if profile.tools && !adapter.supports_tools() {
        return false;
    }
    let model = effective_model_card(&deployment.params, &deployment.upstream_model);
    if profile.vision
        && model
            .get("capabilities")
            .and_then(|capabilities| capabilities.get("vision"))
            .and_then(Json::as_bool)
            != Some(true)
    {
        return false;
    }
    adapter.supports_streaming() || adapter.supports_buffered()
}

fn shape_name(shape: ClientShape) -> &'static str {
    match shape {
        ClientShape::OpenAiChat => "chat.completions",
        ClientShape::OpenAiResponses => "responses",
        _ => "unsupported",
    }
}
