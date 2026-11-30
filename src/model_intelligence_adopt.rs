use crate::*;
/* Version adoption: every recorded successor edge is retried on each pass
until the provider actually lists the new model, so a release seen first on
one provider still reaches the others once their catalogues show it.

- Tier groups float: each enabled
  deployment moves to the newest successor its own provider lists.
- Version-named groups (gpt-6.1-sol) stay pinned; the successor gets its own
  public group (gpt-6.2-sol) cloned from the predecessor's deployments.

The caller holds routing_update. Writes use the admin editor's guarded path. */

/// Highest-versioned model reachable from `start` that `listed` offers.
fn newest_listed(start: &str, edges: &[(String, String)], listed: &[String]) -> Option<String> {
    let mut frontier = vec![start.to_string()];
    let mut seen = BTreeSet::from([start.to_string()]);
    let mut best: Option<(Vec<u64>, String)> = None;
    while let Some(current) = frontier.pop() {
        for (_, next) in edges.iter().filter(|(from, _)| *from == current) {
            if !seen.insert(next.clone()) {
                continue;
            }
            frontier.push(next.clone());
            let Some(exact) = listed.iter().find(|id| model_basename(id) == *next) else {
                continue;
            };
            let version = parse_versioned(next).map(|(_, v, _)| v).unwrap_or_default();
            if best.as_ref().is_none_or(|(top, _)| version > *top) {
                best = Some((version, exact.clone()));
            }
        }
    }
    best.map(|(_, exact)| exact)
}

fn pinned_group(name: &str) -> bool {
    name.ends_with("/*") || parse_versioned(&model_basename(name)).is_some()
}

fn retarget(deployment: &mut DeploymentConfig, exact: &str) {
    deployment.upstream_model = exact.to_string();
    // An explicit card described the previous model; the new one resolves
    // through its inventory card instead.
    if let Json::Object(fields) = &mut deployment.params {
        fields.remove("model_card");
    }
    migrate_params_for(exact, &mut deployment.params);
}

pub(crate) fn adopt_new_versions(state: &Arc<AppState>) -> Vec<String> {
    if !state.generation.background_enabled() || !auto_bump_enabled(&state.db) {
        return Vec::new();
    }
    let edges: Vec<(String, String)> = match state.db.successor_edges() {
        Ok(rows) => rows
            .into_iter()
            .map(|(from, to)| (model_basename(&from), model_basename(&to)))
            .filter(|(from, to)| !contradicts_successor(from, to))
            .collect(),
        Err(error) => {
            eprintln!("[model-intelligence] successor edges unreadable: {error}");
            return Vec::new();
        }
    };
    if edges.is_empty() {
        return Vec::new();
    }
    let mut listed: HashMap<String, Vec<String>> = HashMap::new();
    for row in state.db.load_discovery(None).unwrap_or_default() {
        if let (Some(provider), Some(model)) = (
            row.get("provider_id").and_then(Json::as_str),
            row.get("model_id").and_then(Json::as_str),
        ) {
            listed
                .entry(provider.to_string())
                .or_default()
                .push(model.to_string());
        }
    }
    let current = state.routing.read().expect("routing lock").clone();
    let mut registry = current.clone();
    let mut changes: Vec<String> = Vec::new();
    let mut counts: BTreeMap<(String, String), u64> = BTreeMap::new();

    for deployment in registry.deployments.iter_mut() {
        if !deployment.enabled || pinned_group(&deployment.model_group) {
            continue;
        }
        let old = model_basename(&deployment.upstream_model);
        let offered = listed
            .get(&deployment.provider_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let Some(exact) = newest_listed(&old, &edges, offered) else {
            continue;
        };
        retarget(deployment, &exact);
        *counts.entry((old, model_basename(&exact))).or_default() += 1;
    }

    for (from, to) in &edges {
        if registry.model_groups.iter().any(|group| group.name == *to) {
            continue;
        }
        let Some(source) = registry
            .model_groups
            .iter()
            .find(|group| group.name == *from && group.enabled)
            .cloned()
        else {
            continue;
        };
        let mut clones = Vec::new();
        for deployment in registry
            .deployments
            .iter()
            .filter(|d| d.enabled && d.model_group == *from)
        {
            let offered = listed
                .get(&deployment.provider_id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let Some(exact) = offered.iter().find(|id| model_basename(id) == *to) else {
                continue;
            };
            let id = format!("{}:{to}", deployment.provider_id);
            if registry.deployments.iter().any(|d| d.id == id) {
                continue;
            }
            let mut clone = deployment.clone();
            clone.id = id;
            clone.model_group = to.clone();
            retarget(&mut clone, exact);
            clones.push(clone);
        }
        if clones.is_empty() {
            continue;
        }
        registry.model_groups.push(ModelGroup {
            name: to.clone(),
            ..source
        });
        changes.push(format!(
            "group {to} added from {from} ({} routes)",
            clones.len()
        ));
        registry.deployments.extend(clones);
    }

    if counts.is_empty() && changes.is_empty() {
        return Vec::new();
    }
    if let Err(error) = validate_routing_registry(&registry)
        .and_then(|()| validate_routing_transition(&current, &registry))
        .and_then(|()| state.db.replace_routing(&registry))
    {
        eprintln!("[model-intelligence] version adoption rejected: {error}");
        return Vec::new();
    }
    for ((from, to), count) in &counts {
        let _ = state.db.record_version_bump(from, to, *count);
        changes.push(format!("{from} to {to}"));
    }
    for change in &changes {
        state.live_events.emit(
            live_events::LiveEvent::request(
                "model_bump",
                &state.live_events.request_id(),
                change,
                "auto_version_bump",
            )
            .outcome(200, 0),
        );
        eprintln!("[model-intelligence] {change}");
    }
    apply_routing_snapshot(state, registry);
    changes
}
