//! Zero-as-unlimited generation deadline policy.
//!
//! A provider `timeout_ms` of zero opts a generation out of every artificial
//! Mantice deadline, matching libcurl `CURLOPT_TIMEOUT_MS=0`.
//! Operations that must stay finite (connect, handshake, probe, poll,
//! credential refresh) take an explicit ceiling instead of inheriting zero.

use std::time::{Duration, Instant};

/// Finite generation budget for `timeout_ms`; `None` when unlimited.
pub fn duration(timeout_ms: u64) -> Option<Duration> {
    (timeout_ms != 0).then(|| Duration::from_millis(timeout_ms))
}

/// Budget left after `elapsed`: `None` when unlimited, `Some(Duration::ZERO)`
/// once a finite budget is exhausted.
pub fn remaining(timeout_ms: u64, elapsed: Duration) -> Option<Duration> {
    duration(timeout_ms).map(|budget| budget.saturating_sub(elapsed))
}

/// `configured` capped at `ceiling_ms`; zero yields `ceiling_ms` itself.
pub fn bounded_ms(configured: u64, ceiling_ms: u64) -> u64 {
    if configured == 0 {
        ceiling_ms
    } else {
        configured.min(ceiling_ms)
    }
}

/// Absolute deadline for a finite `timeout`; `None` when unlimited.
pub fn deadline_in(timeout: Duration) -> Option<Instant> {
    (!timeout.is_zero()).then(|| Instant::now() + timeout)
}

/// `timeout` capped at `ceiling`; a zero `timeout` yields `ceiling` itself.
pub fn bounded_or(timeout: Duration, ceiling: Duration) -> Duration {
    if timeout.is_zero() {
        ceiling
    } else {
        timeout.min(ceiling)
    }
}
