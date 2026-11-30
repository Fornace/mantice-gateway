//! Google RPC status envelopes used by the Gemini API.
use super::*;
use crate::routing::failure::{duration_seconds, reset_timestamp};

pub(super) fn is_google(value: &Json) -> Option<&Json> {
    let error = value.get("error")?;
    // Google's RPC envelope is the one that numbers `code` and names `status`.
    (error.get("code").and_then(Json::as_u64).is_some() && error.get("status").is_some())
        .then_some(error)
}

pub(super) fn classify(value: &Json, status: u16, now: u64) -> ProviderDiagnosis {
    let error = is_google(value).expect("checked by caller");
    let status_text = error
        .get("status")
        .and_then(Json::as_str)
        .map(str::to_string);
    let message = error.get("message").and_then(Json::as_str);
    let empty: &[Json] = &[];
    let details = error
        .get("details")
        .and_then(Json::as_array)
        .unwrap_or(empty);
    let reason = detail_string(details, "reason");
    let mut diagnosis = ProviderDiagnosis {
        envelope: "google_rpc",
        rule: "google.status",
        status_text: status_text.clone(),
        code: reason.clone(),
        message: bounded(message),
        help_url: details
            .iter()
            .filter_map(|detail| detail.get("links").and_then(Json::as_array))
            .flatten()
            .find_map(|link| link.get("url").and_then(Json::as_str))
            .map(str::to_string),
        ..Default::default()
    };

    // Without a quota reason or reset evidence, treat RESOURCE_EXHAUSTED as a
    // short-lived rate limit rather than quarantining the route for quota exhaustion.
    let bare_exhausted = status_text.as_deref() == Some("RESOURCE_EXHAUSTED")
        && reason.is_none()
        && google_reset(details, now).0.is_none();
    if bare_exhausted {
        diagnosis.rule = "google.resource_exhausted";
        diagnosis.kind = DiagnosisKind::RateLimited;
        diagnosis.scope = google_scope(message, detail_metadata(details, "model").as_deref());
        return diagnosis;
    }
    if reason.as_deref() == Some("QUOTA_EXHAUSTED")
        || status_text.as_deref() == Some("RESOURCE_EXHAUSTED")
    {
        diagnosis.rule = "google.quota_exhausted";
        diagnosis.kind = DiagnosisKind::QuotaExhausted;
        diagnosis.scope = google_scope(message, detail_metadata(details, "model").as_deref());
        let (reset_at, source) = google_reset(details, now);
        diagnosis.reset_at = reset_at;
        diagnosis.reset_source = source;
        return diagnosis;
    }
    if reason.as_deref() == Some("SUBSCRIPTION_REQUIRED") {
        diagnosis.rule = "google.subscription_required";
        diagnosis.kind = DiagnosisKind::Entitlement;
        return diagnosis;
    }
    diagnosis.kind = match status_text.as_deref() {
        Some("PERMISSION_DENIED") => DiagnosisKind::Entitlement,
        Some("UNAUTHENTICATED") => DiagnosisKind::Authentication,
        Some("INVALID_ARGUMENT" | "FAILED_PRECONDITION" | "OUT_OF_RANGE") => {
            DiagnosisKind::BadRequest
        }
        Some("UNAVAILABLE" | "INTERNAL" | "DEADLINE_EXCEEDED") => DiagnosisKind::ServerError,
        _ => from_status(status),
    };
    diagnosis
}

fn detail_string(details: &[Json], key: &str) -> Option<String> {
    details
        .iter()
        .find_map(|detail| detail.get(key).and_then(Json::as_str))
        .map(str::to_string)
}

fn detail_metadata(details: &[Json], key: &str) -> Option<String> {
    details
        .iter()
        .filter_map(|detail| detail.get("metadata"))
        .find_map(|metadata| metadata.get(key).and_then(Json::as_str))
        .map(str::to_string)
}

fn google_scope(message: Option<&str>, model: Option<&str>) -> Option<String> {
    let individual =
        message.is_some_and(|text| text.to_ascii_lowercase().contains("individual quota"));
    match (individual, model) {
        (true, Some(model)) => Some(format!("individual quota on {model}")),
        (true, None) => Some("individual quota".to_string()),
        (false, Some(model)) => Some(format!("quota on {model}")),
        (false, None) => None,
    }
}

/// Absolute stamp wins; otherwise the longest stated delay. `retryDelay` alone
/// is a throttle hint, but under RESOURCE_EXHAUSTED it is the reset distance.
fn google_reset(details: &[Json], now: u64) -> (Option<u64>, Option<ResetSource>) {
    if let Some(reset) =
        detail_metadata(details, "quotaResetTimeStamp").and_then(|value| reset_timestamp(&value))
    {
        return (Some(reset), Some(ResetSource::ProviderTimestamp));
    }
    let delay = ["quotaResetDelay", "retryDelay"]
        .iter()
        .filter_map(|key| {
            detail_metadata(details, key)
                .or_else(|| detail_string(details, key))
                .and_then(|value| duration_seconds(&value))
        })
        .max();
    match delay {
        Some(delay) => (
            Some(now.saturating_add(delay)),
            Some(ResetSource::ProviderDuration),
        ),
        None => (None, None),
    }
}
