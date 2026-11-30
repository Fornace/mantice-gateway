//! Request-specific route ranking and catalog lookup for non-text content.
//!
//! `select_candidates` deliberately refuses to let model cards skip a route:
//! cards lie, and a card-based pre-flight filter once hid healthy capacity.
//! Ranking is the weaker instrument that keeps that guarantee. Every route
//! stays in the plan and is still attempted; a request carrying images simply
//! reaches the routes whose evidence says they can read images first.
//!
//! Group membership is an operator's availability decision. It was never a
//! claim that every member reads the same content parts, so a heterogeneous
//! group normally mixes them.

use crate::*;

/// Rank routes for this request's content. Two decisions, in this order:
///
/// 1. **A route with evidence it cannot read the content goes last**, ahead of
///    nothing, across the whole group chain. This is the one place capability
///    outranks the operator's fallback order, and it has to: a text-only route
///    is not a cheaper way to answer an image, it is a guaranteed refusal with
///    the whole transcript uploaded first. Ranking it behind a fallback group's
///    capable route is what lets the operator's existing chain rescue content
///    the primary group cannot read at all.
/// 2. **Everything else keeps the operator's chain order**, with positive
///    evidence first inside each group. A route nobody has described keeps its
///    tier: promoting a fallback group over it would silently downgrade the
///    model tier for every request carrying an attachment, and it may well read
///    the content — if it refuses, failover reaches the capable route anyway,
///    one attempt later.
pub(crate) fn rank_for_content(candidates: &mut [Candidate], body: Option<&Json>) {
    if candidates.len() < 2 {
        return;
    }
    let Some(modalities) = body
        .map(request_modalities)
        .filter(|kinds| !kinds.is_empty())
    else {
        return;
    };
    // Sorting is stable, so routes that share a key keep the operator priority,
    // weight and stickiness order `select_candidates` gave them.
    candidates.sort_by_key(|candidate| {
        let evidence = deployment_carries(&candidate.deployment.config, &modalities);
        (
            evidence == ModalityEvidence::DoesNotRead,
            candidate.failover_depth,
            evidence != ModalityEvidence::Reads,
        )
    });
}

/// Public models this caller can send this content to right now.
///
/// Bounded, and filtered the three ways a client would filter it by hand: the
/// group chain that just failed is excluded (it was tried and it refused, so
/// its cards are the ones that lied), then the token's own allow-list, then
/// current route health. Naming a model that is quota-dead, forbidden, or
/// already exhausted turns one dead end into two.
pub(crate) fn models_reading(
    state: &AppState,
    token_hash: Option<&str>,
    exhausted_model: &str,
    modalities: &BTreeSet<Modality>,
) -> Vec<String> {
    const MAX_SUGGESTIONS: usize = 6;
    let routing = state.routing.read().expect("routing lock");
    let resolved = routing
        .aliases
        .get(exhausted_model)
        .cloned()
        .unwrap_or_else(|| exhausted_model.to_string());
    let exhausted = routing_group_chain(&routing, &resolved)
        .into_iter()
        .map(|(group, _)| group)
        .collect::<BTreeSet<_>>();
    let circuits = state.route_circuits.lock().expect("route circuits lock");
    let now = unix_seconds();
    let mut names = Vec::new();
    for group in &routing.model_groups {
        if !group.enabled || !group.public || group.name.ends_with("/*") {
            continue;
        }
        if !group.mode.eq_ignore_ascii_case("chat") || exhausted.contains(&group.name) {
            continue;
        }
        let serves = routing.deployments.iter().any(|deployment| {
            deployment.enabled
                && deployment.model_group == group.name
                && deployment_carries(deployment, modalities) == ModalityEvidence::Reads
                && !circuits
                    .get(&(
                        deployment.provider_id.clone(),
                        deployment.upstream_model.clone(),
                    ))
                    .is_some_and(|circuit| circuit.open_until > now || circuit.probe_inflight)
        });
        if !serves {
            continue;
        }
        if token_hash.is_some_and(|hash| !token_allows_model(state, hash, &group.name)) {
            continue;
        }
        names.push(group.name.clone());
        if names.len() == MAX_SUGGESTIONS {
            break;
        }
    }
    names
}
