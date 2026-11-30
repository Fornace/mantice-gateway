//! Account-aware initial placement for multi-account tiers (R5).
//!
//! When a session without an existing binding first lands on a tier that is
//! served by several provider accounts (same model group, failover depth and
//! priority, e.g. a plan-account pool), the account is chosen by normalized
//! account load: the account's deployment inflight counters aggregated by
//! provider account identity, divided by its tier weight. Existing weight and
//! the affinity (stable slot) order break ties deterministically. The session
//! key is then bound to that account and later turns reuse the binding while
//! the account stays eligible; a circuit-open account keeps the binding and
//! the session falls through only while it cools. Bindings expire idle after
//! 20 minutes (the session-recovery TTL convention) and are invalidated when
//! the destination disappears from the tier.
//!
//! No hard concurrency caps, no per-turn rebalancing of bound sessions, no
//! changes to priorities, weights or auto_optimize: this composes with the
//! stable weighted slots, which keep the intra-tier order this module leads.

use crate::*;
use std::sync::{Mutex, OnceLock};

const TTL_SECONDS: u64 = 1_200;
const MAX_ROWS: usize = 4_096;

struct Binding {
    account: String,
    expires_at: u64,
}

fn bindings() -> &'static Mutex<HashMap<String, Binding>> {
    static BINDINGS: OnceLock<Mutex<HashMap<String, Binding>>> = OnceLock::new();
    BINDINGS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn tier_of(candidate: &Candidate) -> (&str, u64, u64) {
    (
        candidate.group.as_str(),
        candidate.failover_depth,
        candidate.deployment.config.priority,
    )
}

/// Apply placement to the leading tier of an already-ordered candidate plan.
/// Takes the caller's deployments snapshot (selection already holds one).
pub(crate) fn place(
    deployments: &[Arc<Deployment>],
    session_key: Option<&str>,
    candidates: &mut [Candidate],
) {
    place_at(deployments, session_key, candidates, unix_seconds());
}

fn place_at(
    deployments: &[Arc<Deployment>],
    session_key: Option<&str>,
    candidates: &mut [Candidate],
    now: u64,
) {
    let Some(session_key) = session_key else {
        return;
    };
    // An empty plan means every route of the requested group is quarantined
    // (or the group has no ready route at all). There is nothing to place,
    // and the request will fail as a no-route outcome; asking for the leading
    // tier here once killed the whole gateway under panic=abort when the
    // model-intelligence judge re-queried a fully cooled group.
    let leading = candidates.first().map(tier_of);
    let Some(leading) = leading else {
        return;
    };
    let block_len = 1 + candidates
        .iter()
        .skip(1)
        .take_while(|candidate| tier_of(candidate) == leading)
        .count();
    let (group, _, priority) = leading;
    let group = group.to_string();
    let block = &mut candidates[..block_len];
    // Invalidate a stale binding even when the tier has shrunk to one account,
    // so a later re-expansion places fresh instead of leading with a ghost.
    let multi_account = block
        .iter()
        .map(|candidate| candidate.deployment.config.provider_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        >= 2;
    if let Some(account) = live_binding(session_key, now) {
        if block
            .iter()
            .any(|candidate| candidate.deployment.config.provider_id == account)
        {
            lead_account(block, &account);
            renew(session_key, now);
            return;
        }
        if account_deployed(deployments, &group, priority, &account) {
            // Circuit-open fall-through: keep the binding, serve the session
            // from the next account in the stable order.
            return;
        }
        forget(session_key); // the destination disappeared from the tier
    }
    if !multi_account {
        return; // single-account tier: the stable slots already decide
    }
    let Some(account) = choose_account(deployments, block, &group, priority) else {
        return;
    };
    lead_account(block, &account);
    remember(session_key, &account, now);
}

fn live_binding(session_key: &str, now: u64) -> Option<String> {
    bindings()
        .lock()
        .ok()?
        .get(session_key)
        .filter(|binding| binding.expires_at > now)
        .map(|binding| binding.account.clone())
}

fn renew(session_key: &str, now: u64) {
    if let Ok(mut bindings) = bindings().lock()
        && let Some(binding) = bindings.get_mut(session_key)
    {
        binding.expires_at = now + TTL_SECONDS;
    }
}

fn forget(session_key: &str) {
    if let Ok(mut bindings) = bindings().lock() {
        bindings.remove(session_key);
    }
}

fn remember(session_key: &str, account: &str, now: u64) {
    let Ok(mut bindings) = bindings().lock() else {
        return;
    };
    bindings.retain(|_, binding| binding.expires_at > now);
    while bindings.len() >= MAX_ROWS {
        let Some(victim) = bindings
            .iter()
            .min_by_key(|(_, binding)| binding.expires_at)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        bindings.remove(&victim);
    }
    bindings.insert(
        session_key.to_string(),
        Binding {
            account: account.to_string(),
            expires_at: now + TTL_SECONDS,
        },
    );
}

/// The bound account still has an enabled deployment in this tier, so an
/// absent ready route means it is cooling, not gone.
fn account_deployed(
    deployments: &[Arc<Deployment>],
    group: &str,
    priority: u64,
    account: &str,
) -> bool {
    deployments.iter().any(|deployment| {
        deployment.config.enabled
            && deployment.config.model_group == group
            && deployment.config.priority == priority
            && deployment.config.provider_id == account
    })
}

/// Lowest normalized account load (inflight per unit of tier weight) wins;
/// higher tier weight, then affinity order, break ties deterministically.
fn choose_account(
    deployments: &[Arc<Deployment>],
    block: &[Candidate],
    group: &str,
    priority: u64,
) -> Option<String> {
    let mut accounts: Vec<(String, usize)> = Vec::new(); // account, affinity position
    for (position, candidate) in block.iter().enumerate() {
        let account = candidate.deployment.config.provider_id.clone();
        if !accounts.iter().any(|(known, _)| *known == account) {
            accounts.push((account, position));
        }
    }
    let loads = accounts
        .into_iter()
        .map(|(account, affinity)| {
            let (mut inflight, mut weight) = (0_u64, 0_u64);
            for deployment in deployments.iter().filter(|deployment| {
                deployment.config.enabled
                    && deployment.config.model_group == group
                    && deployment.config.priority == priority
                    && deployment.config.provider_id == account
            }) {
                inflight += deployment
                    .health
                    .lock()
                    .expect("deployment health lock")
                    .inflight;
                weight += deployment.config.weight.max(1);
            }
            (account, inflight, weight, affinity)
        })
        .collect::<Vec<_>>();
    loads
        .into_iter()
        .min_by(|left, right| {
            // Cross-multiplied fixed point: inflight/weight compared exactly.
            let left_load = u128::from(left.1) * u128::from(right.2.max(1));
            let right_load = u128::from(right.1) * u128::from(left.2.max(1));
            (left_load, right.2.cmp(&left.2), left.3).cmp(&(
                right_load,
                left.2.cmp(&right.2),
                right.3,
            ))
        })
        .map(|(account, _, _, _)| account)
}

/// Stable-partition the block so the account's candidates lead it.
fn lead_account(block: &mut [Candidate], account: &str) {
    let mut owned = Vec::new();
    let mut others = Vec::new();
    for candidate in block.iter() {
        if candidate.deployment.config.provider_id == account {
            owned.push(candidate.clone());
        } else {
            others.push(candidate.clone());
        }
    }
    owned.extend(others);
    block.clone_from_slice(&owned);
}

#[cfg(test)]
mod tests;
