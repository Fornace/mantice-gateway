use crate::*;
mod order;
use super::cache_placement;

/// Candidate selection over the model group chain (the group plus its
/// configured fallback groups).
///
/// The only pre-flight exclusions are physical impossibilities: absent
/// provider state, a provider protocol that cannot carry the client shape,
/// an adapter unable to encode the required tools or content, and a
/// stream/buffer combination with no delivery bridge. Card-derived
/// capabilities (context window, tools, vision) never skip a route: cards
/// differ from reality, so every route stays in the plan and real upstream
/// rejections drive failover through the chain. Context overflow is already
/// a health-neutral reactive miss (`SemanticMiss::Context`).
///
/// Ranking is separate from exclusion and happens after this function, in
/// `routing::rank_for_content`: a request carrying images is attempted on
/// vision-carded routes first, because ordering a route last costs latency
/// while dropping it costs availability.
pub(crate) fn select_candidates(
    state: &AppState,
    session_key: Option<&str>,
    requested_model: &str,
    shape: ClientShape,
    stream_requested: bool,
    body: Option<&Json>,
) -> CandidatePlan {
    let uses_tools = body.is_some_and(provider_adapters::request_uses_tools);
    let non_text = body.is_some_and(provider_adapters::request_has_non_text_parts);
    let now = unix_seconds();
    let sequence = sticky_routing_hash(session_key, state);
    let route_circuits = state
        .route_circuits
        .lock()
        .expect("route circuits lock")
        .clone();
    let routing = state.routing.read().expect("routing lock").clone();
    let resolved = routing
        .aliases
        .get(requested_model)
        .cloned()
        .or_else(|| {
            requested_model
                .strip_prefix("fornace/")
                .or_else(|| requested_model.strip_prefix("mantice/"))
                .and_then(|stripped| {
                    routing.aliases.get(stripped).cloned().or_else(|| {
                        routing
                            .model_groups
                            .iter()
                            .find(|g| g.name == stripped)
                            .map(|g| g.name.clone())
                    })
                })
        })
        .unwrap_or_else(|| requested_model.to_string());
    let auto_optimize = routing
        .model_groups
        .iter()
        .find(|group| group.name == resolved)
        .is_some_and(|group| group.auto_optimize);
    let mut groups = routing_group_chain(&routing, &resolved);
    let registry_group_known = !groups.is_empty();
    // Explicit provider/model binds only existing exact deployments. Existing
    // groups, aliases and wildcard passthrough keep their original selection.
    let pinned = if groups.is_empty() {
        requested_model.split_once('/').filter(|(provider, model)| {
            routing
                .deployments
                .iter()
                .any(|d| d.provider_id == *provider && d.upstream_model == *model)
        })
    } else {
        None
    };
    if let Some((provider, model)) = pinned {
        for deployment in routing
            .deployments
            .iter()
            .filter(|d| d.provider_id == provider && d.upstream_model == model)
        {
            if !groups
                .iter()
                .any(|(group, _)| *group == deployment.model_group)
            {
                groups.push((deployment.model_group.clone(), 0));
            }
        }
    }
    if groups.is_empty()
        && let Some((prefix, _)) = requested_model.split_once('/')
    {
        groups.push((format!("{prefix}/*"), 0));
    }
    let mut facts = RoutePlanFacts {
        known_group: registry_group_known
            || groups.iter().any(|(group, _)| {
                routing
                    .deployments
                    .iter()
                    .any(|deployment| deployment_in_group(deployment, group))
            }),
        ..RoutePlanFacts::default()
    };
    let providers = state
        .providers
        .read()
        .expect("providers lock")
        .iter()
        .map(|provider| {
            let id = provider
                .config
                .read()
                .expect("provider config lock")
                .id
                .clone();
            (id, provider.clone())
        })
        .collect::<HashMap<_, _>>();
    let deployments = state.deployments.read().expect("deployments lock").clone();
    let mut ordered = Vec::new();
    for (group, failover_depth) in groups {
        let mut roster = Vec::new();
        for deployment in deployments.iter().filter(|deployment| {
            if let Some((provider, model)) = pinned
                && (deployment.config.provider_id != provider
                    || deployment.config.upstream_model != model)
            {
                return false;
            }
            deployment.config.model_group == group
                || group.strip_suffix("/*").is_some_and(|prefix| {
                    deployment.config.model_group.ends_with("/*")
                        && deployment.config.provider_id == prefix
                })
        }) {
            facts.configured_routes = facts.configured_routes.saturating_add(1);
            let upstream_model = effective_upstream_model(&deployment.config, requested_model);
            let route_key = (
                deployment.config.provider_id.clone(),
                upstream_model.clone(),
            );
            let Some(provider) = providers.get(&deployment.config.provider_id) else {
                facts.configuration_error_routes =
                    facts.configuration_error_routes.saturating_add(1);
                continue;
            };
            let provider_config = provider.config.read().expect("provider config lock");
            if !provider_supports_shape(&provider_config, shape) {
                facts.mismatches.shape = facts.mismatches.shape.saturating_add(1);
                facts.incompatible_routes = facts.incompatible_routes.saturating_add(1);
                continue;
            }
            let chat_capabilities_apply = matches!(
                shape,
                ClientShape::OpenAiChat
                    | ClientShape::OpenAiCompletion
                    | ClientShape::OpenAiResponses
                    | ClientShape::Anthropic
            );
            let mut delivery = DeliveryStrategy::Native;
            if chat_capabilities_apply {
                let adapter = provider_adapters::for_model(provider, &upstream_model);
                // Delivery is bridged, never skipped: a streaming client on a
                // buffered-only route receives the buffered response (with the
                // X-Mantice-Streaming fallback header), and a buffered client on
                // a streaming-only route receives the aggregated stream, for every
                // provider protocol. Only an adapter that supports neither mode
                // is physically undeliverable.
                let tools = uses_tools && !adapter.supports_tools();
                let content = non_text
                    && (!adapter.supports_vision()
                        || provider_adapters::collapses_to_text(&adapter));
                facts.mismatches.tools += u64::from(tools);
                facts.mismatches.content += u64::from(content);
                let mut incompatible = tools || content;
                if stream_requested && !adapter.supports_streaming() {
                    if adapter.supports_buffered() {
                        delivery = DeliveryStrategy::BufferedToStream;
                    } else {
                        facts.mismatches.streaming = facts.mismatches.streaming.saturating_add(1);
                        incompatible = true;
                    }
                }
                if !stream_requested && !adapter.supports_buffered() {
                    if adapter.supports_streaming() {
                        delivery = DeliveryStrategy::StreamToBuffered;
                    } else {
                        facts.mismatches.buffered = facts.mismatches.buffered.saturating_add(1);
                        incompatible = true;
                    }
                }
                if incompatible {
                    facts.incompatible_routes = facts.incompatible_routes.saturating_add(1);
                    continue;
                }
            }
            if body.is_some_and(|body| {
                !super::image_admission::eligible(&provider_config, &deployment.config, body)
            }) {
                facts.mismatches.content = facts.mismatches.content.saturating_add(1);
                facts.incompatible_routes = facts.incompatible_routes.saturating_add(1);
                continue;
            }
            facts.compatible_routes = facts.compatible_routes.saturating_add(1);
            if !deployment.config.enabled || !provider_config.enabled {
                facts.unavailable_routes = facts.unavailable_routes.saturating_add(1);
                continue;
            }
            let capability_limit = route_output_limit(
                state,
                &route_key,
                &deployment.config.params,
                &upstream_model,
            );
            let model_card = effective_model_card(&deployment.config.params, &upstream_model);
            let input_limit = card_limit(&model_card, "max_input_tokens");
            let deployment_health = deployment.health.lock().expect("deployment health lock");
            let score = if auto_optimize {
                let provider_health = provider.health.lock().expect("provider health lock");
                deployment.config.priority.saturating_mul(1_000_000_000)
                    + deployment_health
                        .inflight
                        .saturating_mul(1_000_000)
                        .saturating_div(deployment.config.weight.max(1))
                    + deployment_health.ewma_micros
                    + deployment_health.failures.saturating_mul(100_000_000)
                    + provider_health.failures.saturating_mul(10_000_000)
            } else {
                // Manual mode preserves operator priority exactly.
                deployment.config.priority
            };
            drop(deployment_health);
            let roster_entry = |candidate: Option<Candidate>| order::Entry {
                score,
                weight: deployment.config.weight.max(1),
                id: deployment.config.id.clone(),
                deferred: candidate.is_none(),
                candidate,
            };
            if let Some(circuit) = route_circuits.get(&route_key)
                && (circuit.open_until > now || circuit.probe_inflight)
            {
                let recovery = if circuit.open_until > now {
                    circuit.open_until - now
                } else {
                    1
                };
                facts.unavailable_routes = facts.unavailable_routes.saturating_add(1);
                facts.failure_classes.record(circuit.failure_class);
                if facts.excluded.len() < MAX_EXCLUDED {
                    facts.excluded.push(AttemptOutcome {
                        provider_id: deployment.config.provider_id.clone(),
                        deployment_id: deployment.config.id.clone(),
                        upstream_model: upstream_model.clone(),
                        stage: "quarantined",
                        status: circuit.last_status,
                        error: circuit.last_error.clone(),
                        retry_after: None,
                    });
                }
                if circuit.failure_class.is_waitable() {
                    facts.transient_unavailable_routes =
                        facts.transient_unavailable_routes.saturating_add(1);
                    facts.retry_after_seconds =
                        Some(facts.retry_after_seconds.unwrap_or(recovery).min(recovery));
                } else if circuit.failure_class == RouteFailureClass::QuotaExhausted
                    && let Some(reset_at) = circuit.recovery_at.filter(|reset| *reset > now)
                {
                    facts.known_quota_recovery_routes =
                        facts.known_quota_recovery_routes.saturating_add(1);
                    facts.quota_reset_at =
                        Some(facts.quota_reset_at.unwrap_or(reset_at).min(reset_at));
                    facts.quota_retry_after_seconds = Some(
                        facts
                            .quota_retry_after_seconds
                            .unwrap_or(reset_at - now)
                            .min(reset_at - now),
                    );
                } else {
                    facts.probe_after_seconds =
                        Some(facts.probe_after_seconds.unwrap_or(recovery).min(recovery));
                }
                // The cooling route keeps its stable slot span (R3a) and its
                // tier recovery fact (R3b); it never enters the plan.
                facts.record_tier_recovery(
                    failover_depth,
                    deployment.config.priority,
                    circuit,
                    recovery,
                );
                roster.push(roster_entry(None));
                continue;
            }
            roster.push(roster_entry(Some(Candidate {
                provider: provider.clone(),
                deployment: deployment.clone(),
                group: group.clone(),
                failover_depth,
                capability_limit,
                input_limit,
                delivery,
            })));
        }
        // Stable weighted slots (R3a): the roster spans cooling routes too, so
        // one open circuit never re-maps the sessions pinned to the others.
        ordered.extend(
            order::stable_tier_order(sequence, roster)
                .into_iter()
                .flatten(),
        );
    }
    // R5: account-aware initial placement on the leading multi-account tier;
    // a live binding leads its account, a fresh session binds by load.
    cache_placement::place(&deployments, session_key, &mut ordered);
    facts.finalize_recovery();
    facts.assert_complete(ordered.len());
    CandidatePlan {
        candidates: ordered,
        facts,
    }
}

fn deployment_in_group(deployment: &DeploymentConfig, group: &str) -> bool {
    deployment.model_group == group
        || group.strip_suffix("/*").is_some_and(|prefix| {
            deployment.model_group.ends_with("/*") && deployment.provider_id == prefix
        })
}

pub(crate) fn routing_group_chain(registry: &RoutingRegistry, root: &str) -> Vec<(String, u64)> {
    let enabled_groups = registry
        .model_groups
        .iter()
        .filter(|group| group.enabled)
        .map(|group| group.name.as_str())
        .collect::<std::collections::HashSet<_>>();
    if !enabled_groups.contains(root) {
        return Vec::new();
    }
    let mut chain = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pending = vec![(root.to_string(), 0_u64)];
    while let Some((group, depth)) = pending.pop() {
        if !enabled_groups.contains(group.as_str()) || !seen.insert(group.clone()) {
            continue;
        }
        chain.push((group.clone(), depth));
        if let Some(targets) = registry.fallbacks.get(&group) {
            for target in targets.iter().rev() {
                if enabled_groups.contains(target.as_str()) {
                    pending.push((target.clone(), depth + 1));
                }
            }
        }
    }
    chain
}
