use crate::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RequirementMismatches {
    pub(crate) shape: u64,
    pub(crate) buffered: u64,
    pub(crate) streaming: u64,
    pub(crate) tools: u64,
    pub(crate) content: u64,
}

/// Recovery facts for one priority tier of the chain whose routes are all
/// temporarily unavailable right now, scoped by failover depth and priority
/// so same-tier grace (R3b) never crosses the operator's tier ordering.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TierRecovery {
    pub(crate) depth: u64,
    pub(crate) priority: u64,
    /// Seconds until the soonest RateLimited circuit in this tier recovers.
    pub(crate) rate_limited_recovery: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RoutePlanFacts {
    pub(crate) known_group: bool,
    pub(crate) configured_routes: u64,
    pub(crate) incompatible_routes: u64,
    pub(crate) compatible_routes: u64,
    pub(crate) unavailable_routes: u64,
    pub(crate) configuration_error_routes: u64,
    pub(crate) retry_after_seconds: Option<u64>,
    pub(crate) quota_retry_after_seconds: Option<u64>,
    pub(crate) probe_after_seconds: Option<u64>,
    pub(crate) quota_reset_at: Option<u64>,
    pub(crate) transient_unavailable_routes: u64,
    pub(crate) known_quota_recovery_routes: u64,
    pub(crate) mismatches: RequirementMismatches,
    pub(crate) failure_classes: FailureClassCounts,
    /// Per-tier recovery of cooling routes, keyed by (depth, priority).
    pub(crate) tiers: Vec<TierRecovery>,
    /// Routes the plan dropped before the attempt loop could reach them, with
    /// the failure that closed each one. Without this a terminal error can only
    /// report the routes it tried, which reads as "one provider failed" when
    /// eight more were never eligible. Bounded; see `MAX_EXCLUDED`.
    pub(crate) excluded: Vec<AttemptOutcome>,
}

/// Enough to explain a dead plan in a client error body, not a log sink.
pub(crate) const MAX_EXCLUDED: usize = 16;

impl RoutePlanFacts {
    pub(super) fn assert_complete(&self, eligible_routes: usize) {
        debug_assert_eq!(
            self.configured_routes,
            self.incompatible_routes
                .saturating_add(self.compatible_routes)
                .saturating_add(self.configuration_error_routes),
            "every configured route must have one compatibility classification"
        );
        debug_assert_eq!(
            self.compatible_routes,
            self.unavailable_routes
                .saturating_add(eligible_routes as u64),
            "every compatible route must be available or unavailable"
        );
    }

    pub(crate) fn transient_wait_seconds(&self, budget: u64) -> Option<u64> {
        // We need one recovering route, not every route. An exhausted plan or
        // disabled account must not turn a short wait for another provider into
        // an immediate 503. Selection is rerun within the existing wait budget.
        (self.unavailable_routes > 0 && self.transient_unavailable_routes > 0)
            .then_some(self.retry_after_seconds?)
            .filter(|seconds| *seconds <= budget)
    }

    /// A cooling RateLimited route in a tier strictly preferred to every ready
    /// route of this plan recovers within `remaining` seconds: bounded same-tier
    /// grace (R3b). QuotaExhausted never waits here; it keeps its own quota
    /// reset path. `remaining` is the shared routing-wait allowance debited from
    /// request start, so one grace can never exceed the request-wide budget.
    pub(crate) fn tier_grace_wait(&self, ready: (u64, u64), remaining: u64) -> Option<u64> {
        self.tiers
            .iter()
            .filter(|tier| (tier.depth, tier.priority) < ready)
            .filter_map(|tier| tier.rate_limited_recovery)
            .filter(|recovery| *recovery <= remaining)
            .min()
    }

    pub(super) fn record_tier_recovery(
        &mut self,
        depth: u64,
        priority: u64,
        circuit: &RouteCircuit,
        recovery_seconds: u64,
    ) {
        if circuit.failure_class != RouteFailureClass::RateLimited {
            return;
        }
        let tier = self
            .tiers
            .iter_mut()
            .find(|tier| tier.depth == depth && tier.priority == priority);
        match tier {
            Some(tier) => {
                tier.rate_limited_recovery = Some(
                    tier.rate_limited_recovery
                        .unwrap_or(recovery_seconds)
                        .min(recovery_seconds),
                );
            }
            None => self.tiers.push(TierRecovery {
                depth,
                priority,
                rate_limited_recovery: Some(recovery_seconds),
            }),
        }
    }

    pub(super) fn finalize_recovery(&mut self) {
        if self.retry_after_seconds.is_none()
            && self.known_quota_recovery_routes == self.unavailable_routes
        {
            self.retry_after_seconds = self.quota_retry_after_seconds;
        }
    }
}

pub(crate) struct CandidatePlan {
    pub(crate) candidates: Vec<Candidate>,
    pub(crate) facts: RoutePlanFacts,
}

impl CandidatePlan {
    /// The most preferred (failover depth, priority) with a ready route.
    pub(crate) fn best_tier(&self) -> Option<(u64, u64)> {
        self.candidates
            .iter()
            .map(|candidate| {
                (
                    candidate.failover_depth,
                    candidate.deployment.config.priority,
                )
            })
            .min()
    }
}

impl std::ops::Deref for CandidatePlan {
    type Target = Vec<Candidate>;

    fn deref(&self) -> &Self::Target {
        &self.candidates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts_with_tier(depth: u64, priority: u64, rate_limited: Option<u64>) -> RoutePlanFacts {
        let mut facts = RoutePlanFacts::default();
        facts.tiers.push(TierRecovery {
            depth,
            priority,
            rate_limited_recovery: rate_limited,
        });
        facts
    }

    #[test]
    fn grace_waits_only_for_a_strictly_preferred_rate_limited_tier() {
        let facts = facts_with_tier(0, 0, Some(8));
        // Ready routes in tier (0,0): same tier has ready capacity, no wait.
        assert_eq!(facts.tier_grace_wait((0, 0), 30), None);
        // Deeper ready tier: the cooling tier is strictly preferred, wait.
        assert_eq!(facts.tier_grace_wait((1, 0), 30), Some(8));
        assert_eq!(facts.tier_grace_wait((0, 1), 30), Some(8));
    }

    #[test]
    fn grace_never_waits_for_quota_or_deeper_cooling_tiers() {
        // QuotaExhausted tiers never record a RateLimited recovery.
        let mut quota_only = facts_with_tier(0, 0, None);
        quota_only.record_tier_recovery(
            0,
            0,
            &RouteCircuit {
                failure_class: RouteFailureClass::QuotaExhausted,
                ..RouteCircuit::default()
            },
            3,
        );
        assert_eq!(quota_only.tier_grace_wait((1, 0), 30), None);
        // A cooling tier below the ready routes is never waited for.
        let deeper = facts_with_tier(1, 0, Some(2));
        assert_eq!(deeper.tier_grace_wait((0, 0), 30), None);
    }

    #[test]
    fn grace_is_bounded_by_the_shared_budget() {
        let facts = facts_with_tier(0, 0, Some(12));
        assert_eq!(facts.tier_grace_wait((1, 0), 30), Some(12));
        // Recovery that cannot fit the remaining request-wide allowance never
        // waits: descend instead of holding the client past the budget.
        assert_eq!(facts.tier_grace_wait((1, 0), 11), None);
        assert_eq!(facts.tier_grace_wait((1, 0), 0), None);
    }

    #[test]
    fn tier_recovery_records_only_rate_limited_minimums() {
        let mut facts = RoutePlanFacts::default();
        facts.record_tier_recovery(
            0,
            5,
            &RouteCircuit {
                failure_class: RouteFailureClass::Upstream5xx,
                ..RouteCircuit::default()
            },
            1,
        );
        assert!(facts.tiers.is_empty(), "non-waitable classes never record");
        facts.record_tier_recovery(
            0,
            5,
            &RouteCircuit {
                failure_class: RouteFailureClass::RateLimited,
                ..RouteCircuit::default()
            },
            9,
        );
        facts.record_tier_recovery(
            0,
            5,
            &RouteCircuit {
                failure_class: RouteFailureClass::RateLimited,
                ..RouteCircuit::default()
            },
            4,
        );
        facts.record_tier_recovery(
            0,
            6,
            &RouteCircuit {
                failure_class: RouteFailureClass::RateLimited,
                ..RouteCircuit::default()
            },
            7,
        );
        assert_eq!(
            facts.tiers,
            vec![
                TierRecovery {
                    depth: 0,
                    priority: 5,
                    rate_limited_recovery: Some(4),
                },
                TierRecovery {
                    depth: 0,
                    priority: 6,
                    rate_limited_recovery: Some(7),
                },
            ]
        );
    }
}
