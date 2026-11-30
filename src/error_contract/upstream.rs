//! The exhausted-plan error body: 502 while a retry could still succeed,
//! 400 when every route read the request itself as malformed.
use super::*;

/// One route's contribution to an exhausted plan, as the client should see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AttemptOutcome {
    pub(crate) provider_id: String,
    pub(crate) deployment_id: String,
    pub(crate) upstream_model: String,
    /// `quarantined`, `preparation_failed` or `attempted`.
    pub(crate) stage: &'static str,
    /// 0 when no HTTP response arrived.
    pub(crate) status: u16,
    pub(crate) error: String,
    pub(crate) retry_after: Option<String>,
}

/// Enough to explain a dead plan without turning the body into a log dump.
const MAX_REPORTED_ROUTES: usize = 16;
const MAX_REPORTED_ERROR_CHARS: usize = 400;

/// 502: candidates existed and were attempted but failed for reasons other
/// than size (transport, upstream 5xx after failover, ...).
///
/// `message` is the last upstream error, kept first for the clients whose
/// pattern tables read only the message. `details.routes` is the part that was
/// missing: one entry per route the plan gave up on, each carrying the verbatim
/// upstream body *and* the read of it, so a caller can tell "wait 90 seconds"
/// from "this account will not work until Friday" without parsing vendor JSON.
pub(crate) fn upstream_failed_error(
    message: impl Into<String>,
    attempts: &[AttemptOutcome],
    now: u64,
) -> HttpResponse {
    let mut details = Vec::new();
    let mut soonest_retry: Option<u64> = None;
    let mut soonest_quota: Option<u64> = None;
    let diagnoses: Vec<_> = attempts
        .iter()
        .map(|attempt| {
            diagnose(
                attempt.status,
                &attempt.error,
                attempt.retry_after.as_deref(),
                now,
            )
        })
        .collect();
    // Every route read this request as malformed: resending the identical
    // body can only fail the same way, so the exhaustion is terminal and the
    // contract must say so with a 400 instead of a retry-inviting 502.
    let all_rejected = !diagnoses.is_empty()
        && attempts
            .iter()
            .all(|attempt| attempt.stage != "quarantined")
        && diagnoses
            .iter()
            .all(|diagnosis| diagnosis.kind == DiagnosisKind::BadRequest);
    let routes = attempts
        .iter()
        .zip(&diagnoses)
        .take(MAX_REPORTED_ROUTES)
        .map(|(attempt, diagnosis)| {
            if let Some(reset) = diagnosis.reset_at.filter(|reset| *reset > now) {
                let target = if diagnosis.retryable() {
                    &mut soonest_retry
                } else {
                    &mut soonest_quota
                };
                *target = Some(target.unwrap_or(reset).min(reset));
            }
            object([
                ("provider", Json::string(&attempt.provider_id)),
                ("deployment", Json::string(&attempt.deployment_id)),
                ("model", Json::string(&attempt.upstream_model)),
                ("stage", Json::string(attempt.stage)),
                (
                    "http_status",
                    if attempt.status == 0 {
                        Json::Null
                    } else {
                        Json::number(attempt.status)
                    },
                ),
                ("diagnosis", diagnosis.to_json(now)),
                (
                    "raw",
                    Json::string(
                        attempt
                            .error
                            .chars()
                            .take(MAX_REPORTED_ERROR_CHARS)
                            .collect::<String>(),
                    ),
                ),
            ])
        })
        .collect::<Vec<_>>();
    if !routes.is_empty() {
        let failed_routes = attempts
            .iter()
            .map(|attempt| {
                (
                    &attempt.provider_id,
                    &attempt.deployment_id,
                    &attempt.upstream_model,
                )
            })
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        details.push(("routes_failed", Json::number(failed_routes)));
        details.push((
            "upstream_attempts",
            Json::number(
                attempts
                    .iter()
                    .filter(|attempt| attempt.stage == "attempted")
                    .count(),
            ),
        ));
        details.push((
            "quarantined_routes",
            Json::number(
                attempts
                    .iter()
                    .filter(|attempt| attempt.stage == "quarantined")
                    .count(),
            ),
        ));
        details.push(("routes", Json::Array(routes)));
    }
    if let Some(reset) = soonest_retry {
        details.push(("retry_after_seconds", Json::number(reset - now)));
    }
    if let Some(reset) = soonest_quota {
        details.push(("quota_reset_at", Json::number(reset)));
        details.push(("quota_retry_after_seconds", Json::number(reset - now)));
    }
    let message = message.into();
    let mut response = if all_rejected {
        rejected_request_error(&message, details)
    } else {
        contract_error(
            502,
            format!("all providers failed: {message}"),
            "gateway_error",
            "upstream_failed",
            (!details.is_empty()).then(|| object(details)),
        )
    };
    // Only a genuinely retryable route earns a Retry-After. A quota deadline
    // days away must never be advertised as one, or clients sleep on it.
    if let Some(reset) = soonest_retry {
        response
            .headers
            .push(("Retry-After".to_string(), (reset - now).to_string()));
    }
    response
}

/// 400 for a plan where every route diagnosed the request itself as
/// malformed: the same details payload as `upstream_failed_error`, with a
/// terminal status and an explicit top-level `retryable: false` so
/// OpenAI-compatible clients stop instead of retrying the same body.
fn rejected_request_error(message: &str, details: Vec<(&str, Json)>) -> HttpResponse {
    let mut error = object([
        (
            "message",
            Json::string(format!("all providers rejected the request: {message}")),
        ),
        ("type", Json::string("invalid_request_error")),
        ("code", Json::string("upstream_rejected_request")),
        ("retryable", Json::Bool(false)),
    ]);
    if !details.is_empty()
        && let Json::Object(fields) = &mut error
    {
        fields.insert("details".to_string(), object(details));
    }
    HttpResponse::json(
        400,
        object([("type", Json::string("error")), ("error", error)]),
    )
}

#[cfg(test)]
mod tests;
