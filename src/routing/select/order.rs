//! Weighted slot ordering for one priority tier, computed over the STABLE roster.
//!
//! The roster is every enabled, shape/delivery-compatible deployment of the
//! tier. Circuit state is deliberately ignored here: a temporarily unavailable
//! route keeps its weight span so the modulo mapping of every OTHER session is
//! unchanged while it cools, and when its circuit closes the mapping returns to
//! exactly the all-healthy layout. Deferred slots are skipped at attempt time
//! (they never enter the candidate plan), so a cooling route never receives
//! traffic; it only keeps its place in line.

use crate::*;

#[derive(Clone)]
pub(super) struct Entry<T> {
    pub(super) score: u64,
    pub(super) weight: u64,
    pub(super) id: String,
    /// Circuit-open or probing: occupies the stable span, never delivered.
    pub(super) deferred: bool,
    pub(super) candidate: T,
}

/// Order one tier by the session's weighted slot. The candidate whose weight
/// span contains `sequence % total` leads; the rest follow in circular span
/// distance, ties broken by deployment id. Manual mode keeps score as the
/// exact priority, so lower tiers never enter the same bucket.
pub(super) fn stable_tier_order<T>(sequence: u64, entries: Vec<Entry<T>>) -> Vec<T> {
    let mut tier_totals: HashMap<u64, u64> = HashMap::new();
    for entry in &entries {
        *tier_totals.entry(entry.score).or_insert(0_u64) += entry.weight.max(1);
    }
    let mut tier_starts: HashMap<u64, u64> = HashMap::new();
    let mut ranked = entries
        .into_iter()
        .map(|entry| {
            let total_weight = tier_totals[&entry.score].max(1);
            let slot = sequence % total_weight;
            let weight = entry.weight.max(1);
            let start = tier_starts.entry(entry.score).or_insert(0_u64);
            let distance = if slot >= *start && slot < *start + weight {
                0
            } else if *start >= slot {
                *start - slot
            } else {
                total_weight - slot + *start
            };
            *start += weight;
            (
                entry.score,
                distance,
                entry.id,
                entry.deferred,
                entry.candidate,
            )
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| (left.0, left.1, &left.2).cmp(&(right.0, right.1, &right.2)));
    ranked
        .into_iter()
        .filter(|(_, _, _, deferred, _)| !*deferred)
        .map(|(_, _, _, _, candidate)| candidate)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roster(weights: &[(&'static str, u64)], deferred: &[&str]) -> Vec<Entry<&'static str>> {
        weights
            .iter()
            .map(|(id, weight)| Entry {
                score: 0,
                weight: *weight,
                id: (*id).to_string(),
                deferred: deferred.contains(id),
                candidate: *id,
            })
            .collect()
    }

    /// The pre-stability algorithm: weighted slots computed AFTER excluding
    /// unavailable routes. Kept as the parity reference for the all-healthy
    /// mapping and as the documented failure mode when a circuit opens.
    fn legacy_order(
        sequence: u64,
        weights: &[(&'static str, u64)],
        deferred: &[&str],
    ) -> Vec<&'static str> {
        let ready: Vec<&(&'static str, u64)> = weights
            .iter()
            .filter(|(id, _)| !deferred.contains(id))
            .collect();
        let total: u64 = ready
            .iter()
            .map(|(_, weight)| (*weight).max(1))
            .sum::<u64>()
            .max(1);
        let slot = sequence % total;
        let mut walked = Vec::new();
        let mut start = 0_u64;
        for (id, weight) in &ready {
            let weight = (*weight).max(1);
            let distance = if slot >= start && slot < start + weight {
                0
            } else if start >= slot {
                start - slot
            } else {
                total - slot + start
            };
            walked.push((distance, (*id).to_string(), *id));
            start += weight;
        }
        walked.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));
        walked.into_iter().map(|(_, _, id)| id).collect()
    }

    #[test]
    fn all_healthy_mapping_matches_the_previous_algorithm() {
        for weights in [
            vec![("a", 1_u64), ("b", 1), ("c", 1)],
            vec![("a", 2), ("b", 1), ("c", 3)],
            vec![("solo", 5)],
            vec![("a", 4), ("b", 4)],
        ] {
            for sequence in 0..17 {
                assert_eq!(
                    stable_tier_order(sequence, roster(&weights, &[])),
                    legacy_order(sequence, &weights, &[]),
                    "weights {weights:?} sequence {sequence}"
                );
            }
        }
    }

    #[test]
    fn open_circuit_does_not_move_other_sessions() {
        let weights = vec![("a", 1_u64), ("b", 1), ("c", 1)];
        // Sequences pinned to each account while all healthy.
        for (label, sequence) in [("a", 0_u64), ("b", 1), ("c", 2)] {
            assert_eq!(stable_tier_order(sequence, roster(&weights, &[]))[0], label);
        }
        // b opens: a and c sessions keep their exact first choice. The b
        // session falls through to the next span in the stable circular order.
        for (label, sequence) in [("a", 0_u64), ("c", 2)] {
            assert_eq!(
                stable_tier_order(sequence, roster(&weights, &["b"]))[0],
                label,
                "session pinned to {label} must not move"
            );
        }
        assert_eq!(
            stable_tier_order(1, roster(&weights, &["b"])),
            vec!["c", "a"],
            "the cooling route's session falls to the next stable span"
        );
        // The legacy algorithm demonstrably reshuffled the c session to a.
        assert_eq!(legacy_order(2, &weights, &["b"])[0], "a");

        // Uneven weights: a(2) b(1) c(3), b opens; every non-b slot keeps its
        // account and the b slot (sequence 2) falls through to c.
        let uneven = vec![("a", 2_u64), ("b", 1), ("c", 3)];
        for (label, sequence) in [("a", 0_u64), ("a", 1), ("c", 3), ("c", 4), ("c", 5)] {
            assert_eq!(
                stable_tier_order(sequence, roster(&uneven, &["b"]))[0],
                label
            );
        }
        assert_eq!(stable_tier_order(2, roster(&uneven, &["b"]))[0], "c");
    }

    #[test]
    fn recovery_restores_the_original_mapping() {
        let weights = vec![("a", 1_u64), ("b", 1), ("c", 1)];
        for sequence in 0..3 {
            let healthy = stable_tier_order(sequence, roster(&weights, &[]));
            let during = stable_tier_order(sequence, roster(&weights, &["b"]));
            let recovered = stable_tier_order(sequence, roster(&weights, &[]));
            assert_eq!(healthy, recovered, "mapping returns exactly after recovery");
            if sequence != 1 {
                assert_eq!(
                    during.first(),
                    healthy.first(),
                    "sessions not pinned to the cooling route keep their mapping"
                );
            }
        }
    }

    #[test]
    fn multiple_priority_buckets_keep_manual_tier_order() {
        let mut entries = roster(&[("low", 1), ("high", 1)], &[]);
        entries[0].score = 5;
        entries[1].score = 1;
        for sequence in 0..7 {
            assert_eq!(
                stable_tier_order(sequence, entries.clone()),
                vec!["high", "low"],
                "higher-priority (lower score) tier always leads"
            );
        }
    }
}
