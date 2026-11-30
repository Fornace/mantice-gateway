use std::collections::BTreeMap;

use crate::*;

#[derive(Default)]
struct ModelRow {
    deployments: Vec<String>,
    actionable_deployments: Vec<String>,
    discovered: bool,
}

fn model_rows(state: &AppState) -> BTreeMap<(String, String), ModelRow> {
    let routing = state.routing.read().expect("routing lock");
    let provider_actionable: BTreeMap<&str, bool> = routing
        .providers
        .iter()
        .map(|provider| {
            (
                provider.id.as_str(),
                provider.enabled && provider_credentials_configured(provider),
            )
        })
        .collect();
    let enabled_groups: std::collections::BTreeSet<&str> = routing
        .model_groups
        .iter()
        .filter(|group| group.enabled)
        .map(|group| group.name.as_str())
        .collect();
    let mut rows: BTreeMap<(String, String), ModelRow> = BTreeMap::new();
    for deployment in &routing.deployments {
        let row = rows
            .entry((
                deployment.provider_id.clone(),
                deployment.upstream_model.clone(),
            ))
            .or_default();
        row.deployments.push(deployment.id.clone());
        if deployment.enabled
            && enabled_groups.contains(deployment.model_group.as_str())
            && provider_actionable
                .get(deployment.provider_id.as_str())
                .copied()
                .unwrap_or(false)
        {
            row.actionable_deployments.push(deployment.id.clone());
        }
    }
    for provider in &routing.providers {
        for model in provider.adapters.keys() {
            rows.entry((provider.id.clone(), model.clone()))
                .or_default();
        }
    }
    drop(routing);
    for row in state.db.load_discovery(None).unwrap_or_default() {
        let Some(provider) = row.get("provider_id").and_then(Json::as_str) else {
            continue;
        };
        let Some(model) = row.get("model_id").and_then(Json::as_str) else {
            continue;
        };
        rows.entry((provider.to_string(), model.to_string()))
            .or_default()
            .discovered = true;
    }
    let wildcard: BTreeMap<String, Vec<String>> = rows
        .iter()
        .filter(|((_, model), row)| model == "*" && !row.actionable_deployments.is_empty())
        .map(|((provider, _), row)| (provider.clone(), row.actionable_deployments.clone()))
        .collect();
    for ((provider, model), row) in &mut rows {
        if model != "*"
            && row.actionable_deployments.is_empty()
            && let Some(deployments) = wildcard.get(provider)
        {
            row.actionable_deployments = deployments.clone();
        }
    }
    rows
}

pub(super) fn list(state: &AppState) -> HttpResponse {
    let routing = state.routing.read().expect("routing lock");
    let providers: BTreeMap<String, (String, BTreeMap<String, Json>, bool, bool)> = routing
        .providers
        .iter()
        .map(|provider| {
            (
                provider.id.clone(),
                (
                    provider.name.clone(),
                    provider.adapters.clone(),
                    provider.enabled,
                    provider_credentials_configured(provider),
                ),
            )
        })
        .collect();
    drop(routing);
    let rows = model_rows(state)
        .into_iter()
        .map(|((provider_id, model), row)| {
            let provider = providers.get(&provider_id);
            let adapter = provider.and_then(|(_, adapters, _, _)| adapters.get(&model));
            let valid = adapter.is_some_and(|adapter| provider_adapters::validate(adapter).is_ok());
            let actionable = !row.actionable_deployments.is_empty() && model != "*";
            let actionability_reason = if actionable {
                "ready for adapter testing"
            } else if provider.is_none() {
                "provider missing"
            } else if provider.is_some_and(|(_, _, enabled, _)| !enabled) {
                "provider disabled"
            } else if provider.is_some_and(|(_, _, _, credentials)| !credentials) {
                "credential missing"
            } else if row.deployments.is_empty() {
                "no deployment"
            } else if model == "*" {
                "concrete model required"
            } else {
                "no enabled route"
            };
            object([
                ("provider_id", Json::string(&provider_id)),
                (
                    "provider_name",
                    Json::string(
                        provider
                            .map(|(name, _, _, _)| name.as_str())
                            .unwrap_or(&provider_id),
                    ),
                ),
                ("model", Json::string(&model)),
                (
                    "deployments",
                    Json::Array(row.deployments.iter().map(Json::string).collect()),
                ),
                ("discovered", Json::Bool(row.discovered)),
                ("deployed", Json::Bool(!row.deployments.is_empty())),
                ("actionable", Json::Bool(actionable)),
                ("actionability_reason", Json::string(actionability_reason)),
                (
                    "registered",
                    Json::Bool(row.discovered || !row.deployments.is_empty()),
                ),
                (
                    "status",
                    Json::string(if valid {
                        "ready"
                    } else if adapter.is_some() {
                        "invalid"
                    } else {
                        "missing"
                    }),
                ),
                ("adapter_required", Json::Bool(true)),
                ("implicit_safe_adapter", Json::Bool(true)),
                ("adapter", adapter.cloned().unwrap_or(Json::Null)),
            ])
        })
        .collect();
    HttpResponse::json(200, object([("data", Json::Array(rows))]))
}

pub(super) fn registered_model(
    state: &AppState,
    provider_id: &str,
    requested: &str,
) -> Option<String> {
    let basename = model_basename(requested);
    model_rows(state)
        .into_iter()
        .find_map(|((provider, model), row)| {
            (provider == provider_id
                && !row.actionable_deployments.is_empty()
                && (model == requested || model_basename(&model) == basename))
                .then_some(model)
        })
}
