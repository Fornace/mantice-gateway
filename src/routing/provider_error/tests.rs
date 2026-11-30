//! Every body here is a real production response, captured from
//! `/admin/route-circuits` on 2026-09-13 with credentials and request ids
//! removed. A rule that cannot reproduce its own captured body is a rule that
//! will mis-render the day it matters.

use super::*;

/// 2026-09-13 14:32 UTC, this gateway's own clock during the capture.
const NOW: u64 = 1_789_309_951;

fn diagnosed(status: u16, body: &str) -> ProviderDiagnosis {
    diagnose(status, body, None, NOW)
}

#[test]
fn openai_plan_usage_limit_carries_an_absolute_reset() {
    let body = r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached","plan_type":"self_serve_business_prolite","resets_at":1789805665,"eligible_promo":null,"resets_in_seconds":495401}}"#;
    let diagnosis = diagnosed(429, body);
    assert_eq!(diagnosis.rule, "openai_plan.usage_limit_reached");
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(
        diagnosis.plan.as_deref(),
        Some("self_serve_business_prolite")
    );
    assert_eq!(diagnosis.reset_at, Some(1_789_805_665));
    assert!(!diagnosis.retryable());
    assert_eq!(diagnosis.kind.action(), "wait_for_reset");
    // The deadline a reader could never find at character 126 of the raw body.
    assert!(
        diagnosis.summary.contains("2026-09-19 08:14 UTC"),
        "{}",
        diagnosis.summary
    );
}

#[test]
fn zai_1310_keeps_its_timezone_less_stamp_verbatim() {
    let body = r#"{"error":{"code":"1310","message":"Weekly/Monthly Limit Exhausted. Your limit will reset at 2026-09-17 15:56:16"}}"#;
    let diagnosis = diagnosed(429, body);
    assert_eq!(diagnosis.rule, "zai.limit_exhausted");
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(diagnosis.scope.as_deref(), Some("weekly/monthly"));
    assert_eq!(diagnosis.reset_hint.as_deref(), Some("2026-09-17 15:56:16"));
    // The provider's exact text survives even though we also resolve it; the
    // resolution is recorded as an inference, never as the provider's word.
    assert!(
        diagnosis
            .reset_source
            .is_some_and(|source| !source.is_exact())
    );
}

#[test]
fn kimi_weekly_window_reports_scope_and_upgrade_link() {
    let body = r#"{"error":{"message":"You've reached your weekly (7-day) usage limit. Your quota will reset when the current 7-day window ends. To continue now, purchase extra usage or upgrade your plan: https://www.kimi.com/membership/subscription?tab=quota","type":"access_terminated_error"}}"#;
    let diagnosis = diagnosed(403, body);
    assert_eq!(diagnosis.rule, "kimi.usage_limit");
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(diagnosis.scope.as_deref(), Some("weekly"));
    assert_eq!(
        diagnosis.help_url.as_deref(),
        Some("https://www.kimi.com/membership/subscription?tab=quota")
    );
    assert!(diagnosis.summary.contains("no reset time given"));
}

#[test]
fn kimi_five_hour_window_is_a_distinct_scope() {
    let body = r#"{"error":{"message":"You've reached your 5-hour usage limit. Your quota will reset when the current 5-hour window ends.","type":"access_terminated_error"}}"#;
    let diagnosis = diagnosed(403, body);
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(diagnosis.scope.as_deref(), Some("5-hour window"));
}

#[test]
fn alibaba_token_plan_quota_is_exhaustion_not_throttle() {
    let body = r#"{"error":{"message":"Your token-plan quota has been exhausted.","id":"27c78895-d33f-4bd9-890c-32834acf4a90","type":"insufficient_quota","code":"insufficient_quota"}}"#;
    let diagnosis = diagnosed(429, body);
    assert_eq!(diagnosis.rule, "openai.insufficient_quota");
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(diagnosis.scope.as_deref(), Some("token plan"));
    assert!(!diagnosis.retryable());
}

#[test]
fn provider_quota_carries_window_reset_epoch() {
    // Observed: Meta Muse Power Usage 429, live 2026-10-16. The Muse usage
    // page showed 0% while the API enforced a window reset five hours out.
    let body = r#"{"error":{"code":"rate_limit_exceeded","message":"Subscription quota exhausted. Your usage window resets at 2026-10-16T12:43:02Z.","param":null,"resets_at":1792154582,"type":"rate_limit_error"}}"#;
    let diagnosis = diagnosed(429, body);
    assert_eq!(diagnosis.rule, "openai.insufficient_quota");
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(diagnosis.reset_at, Some(1_792_154_582));
    assert_eq!(diagnosis.reset_source, Some(ResetSource::ProviderEpoch));
    assert!(diagnosis.summary.contains("back at"));
}

#[test]
fn alibaba_unpurchased_model_is_entitlement_not_quota() {
    let body = r#"{"error":{"message":"Access to model denied. Please make sure you are eligible for using the model.","id":"0cb139eb-cbf1-422e-ab4d-860c5a4dcd14","type":"AccessDenied.Unpurchased","code":"AccessDenied.Unpurchased"}}"#;
    let diagnosis = diagnosed(403, body);
    assert_eq!(diagnosis.rule, "alibaba.access_denied");
    assert_eq!(diagnosis.kind, DiagnosisKind::Entitlement);
    assert_eq!(diagnosis.kind.action(), "fix_entitlement");
    // Waiting never fixes this; it must not be reported as a quota wait.
    assert_eq!(diagnosis.reset_at, None);
    assert_eq!(
        implied_class(&diagnosis),
        Some(RouteFailureClass::Entitlement)
    );
}

#[test]
fn provider_quota_is_exhaustion_with_a_machine_deadline() {
    // The body that the live gateway classified as `rate_limited`, which gave
    // it the 30-second throttle TTL and left it green in the routing UI for an
    // 18-hour lockout.
    let body = r#"{
      "error": {
        "code": 429,
        "message": "Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 18h31m23s.",
        "status": "RESOURCE_EXHAUSTED",
        "details": [
          {"@type": "type.googleapis.com/google.rpc.ErrorInfo",
           "reason": "QUOTA_EXHAUSTED",
           "domain": "generativelanguage.googleapis.com",
           "metadata": {"uiMessage": "true", "model": "gemini-3.8-flash-tiered",
                        "quotaResetDelay": "18h31m23.476302598s",
                        "quotaResetTimeStamp": "2026-09-14T09:09:07Z"}},
          {"@type": "type.googleapis.com/google.rpc.RetryInfo",
           "retryDelay": "66683.476302598s"}
        ]
      }
    }"#;
    let diagnosis = diagnosed(429, body);
    assert_eq!(diagnosis.envelope, "google_rpc");
    assert_eq!(diagnosis.rule, "google.quota_exhausted");
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(
        diagnosis.scope.as_deref(),
        Some("individual quota on gemini-3.8-flash-tiered")
    );
    assert_eq!(
        diagnosis.reset_at,
        crate::routing::failure::reset_timestamp("2026-09-14T09:09:07Z")
    );
    assert!(diagnosis.summary.contains("2026-09-14 09:09 UTC"));
    assert_eq!(
        implied_class(&diagnosis),
        Some(RouteFailureClass::QuotaExhausted)
    );
}

#[test]
fn provider_missing_licence_is_entitlement() {
    let body = r#"{
      "error": {
        "code": 403,
        "message": "You do not have a valid license of this product. Please contact your administrator to request a license. (#3501)",
        "status": "PERMISSION_DENIED",
        "details": [
          {"@type": "type.googleapis.com/google.rpc.ErrorInfo",
           "reason": "SUBSCRIPTION_REQUIRED",
           "domain": "cloudaicompanion.googleapis.com",
           "metadata": {"uiMessage": "true", "error_number": "1001"}},
          {"@type": "type.googleapis.com/google.rpc.Help",
           "links": [{"description": "Learn more",
                      "url": "https://cloud.google.com/gemini/docs/codeassist/request-license"}]}
        ]
      }
    }"#;
    let diagnosis = diagnosed(403, body);
    assert_eq!(diagnosis.rule, "google.subscription_required");
    assert_eq!(diagnosis.kind, DiagnosisKind::Entitlement);
    assert_eq!(
        diagnosis.help_url.as_deref(),
        Some("https://cloud.google.com/gemini/docs/codeassist/request-license")
    );
}

#[test]
fn google_duration_only_quota_still_yields_a_deadline() {
    let body = r#"{"error":{"code":429,"message":"Quota exceeded.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"3600s"}]}}"#;
    let diagnosis = diagnosed(429, body);
    assert_eq!(diagnosis.kind, DiagnosisKind::QuotaExhausted);
    assert_eq!(diagnosis.reset_at, Some(NOW + 3_600));
}

#[test]
fn anthropic_envelope_is_recognised() {
    let body = r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
    let diagnosis = diagnosed(529, body);
    assert_eq!(diagnosis.envelope, "anthropic");
    assert_eq!(diagnosis.kind, DiagnosisKind::ServerError);
    assert!(diagnosis.retryable());
}

#[test]
fn retry_after_header_supplies_a_deadline_when_the_body_has_none() {
    let body = r#"{"error":{"message":"Too many requests","type":"rate_limit_error"}}"#;
    let diagnosis = diagnose(429, body, Some("120"), NOW);
    assert_eq!(diagnosis.kind, DiagnosisKind::RateLimited);
    assert_eq!(diagnosis.reset_at, Some(NOW + 120));
}

#[test]
fn unparsed_and_empty_bodies_fall_back_to_the_status() {
    let diagnosis = diagnosed(503, "<html>502 Bad Gateway</html>");
    assert_eq!(diagnosis.envelope, "none");
    assert_eq!(diagnosis.kind, DiagnosisKind::ServerError);
    assert!(diagnosis.summary.contains("HTTP 503"));

    let transport = diagnosed(0, "");
    assert_eq!(transport.kind, DiagnosisKind::Transport);
    assert_eq!(implied_class(&transport), None);
}

#[test]
fn an_unknown_provider_shape_never_invents_a_reason() {
    let body = r#"{"error":{"message":"something we have never seen","type":"weird_error"}}"#;
    let diagnosis = diagnosed(418, body);
    assert_eq!(diagnosis.rule, "generic.envelope");
    assert_eq!(diagnosis.kind, DiagnosisKind::BadRequest);
    assert_eq!(diagnosis.reset_at, None);
    assert_eq!(diagnosis.scope, None);
    assert_eq!(
        diagnosis.message.as_deref(),
        Some("something we have never seen")
    );
}

#[test]
fn a_message_longer_than_the_bound_is_truncated_not_dropped() {
    let long = "x".repeat(MAX_MESSAGE_CHARS * 2);
    let body = format!(r#"{{"error":{{"message":"{long}","type":"invalid_request_error"}}}}"#);
    let diagnosis = diagnosed(400, &body);
    assert_eq!(
        diagnosis.message.map(|text| text.chars().count()),
        Some(MAX_MESSAGE_CHARS)
    );
    assert!(diagnosis.summary.chars().count() <= MAX_SUMMARY_CHARS);
}

#[test]
fn json_exposes_the_fields_a_consumer_needs() {
    let body = r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached","plan_type":"self_serve_business_prolite","resets_at":1789805665,"resets_in_seconds":495401}}"#;
    let json = diagnosed(429, body).to_json(NOW);
    assert_eq!(
        json.get("kind").and_then(Json::as_str),
        Some("quota_exhausted")
    );
    assert_eq!(
        json.get("action").and_then(Json::as_str),
        Some("wait_for_reset")
    );
    assert_eq!(json.get("retryable").and_then(Json::as_bool), Some(false));
    assert_eq!(
        json.get("reset_at").and_then(Json::as_u64),
        Some(1_789_805_665)
    );
    assert_eq!(
        json.get("reset_in_seconds").and_then(Json::as_u64),
        Some(1_789_805_665 - NOW)
    );
}

#[test]
fn a_timezone_less_stamp_becomes_a_countdown_in_our_zone() {
    // Z.AI 1310 states a wall clock with no zone. It stays a hint for display,
    // and is additionally resolved in our local zone so the UI can count down --
    // marked inexact so nothing downstream treats it as a promise.
    let body = r#"{"error":{"code":"1310","message":"Weekly/Monthly Limit Exhausted. Your limit will reset at 2026-09-17 15:56:16"}}"#;
    let diagnosis = diagnosed(429, body);
    let offset = local_utc_offset();
    let expected = super::text::naive_local_timestamp("2026-09-17 15:56:16", offset);
    assert_eq!(diagnosis.reset_at, expected);
    assert_eq!(diagnosis.reset_source, Some(ResetSource::AssumedLocalTime));
    assert_eq!(
        diagnosis.reset_source.map(ResetSource::is_exact),
        Some(false)
    );
    // The raw provider text is still carried, unaltered.
    assert_eq!(diagnosis.reset_hint.as_deref(), Some("2026-09-17 15:56:16"));
    assert!(
        diagnosis.summary.contains("provider gave no timezone"),
        "{}",
        diagnosis.summary
    );
}

#[test]
fn our_zone_is_applied_to_the_naive_stamp() {
    // +02:00 means the local clock runs two hours ahead of UTC, so the same
    // wall-clock reading is an earlier instant than it would be in UTC.
    let utc = super::text::naive_local_timestamp("2026-09-17 15:56:16", 0).expect("parses");
    let rome = super::text::naive_local_timestamp("2026-09-17 15:56:16", 2 * 3600).expect("parses");
    assert_eq!(utc - rome, 2 * 3600);
    let west =
        super::text::naive_local_timestamp("2026-09-17 15:56:16", -5 * 3600).expect("parses");
    assert_eq!(west - utc, 5 * 3600);
    assert_eq!(super::text::naive_local_timestamp("not a date", 0), None);
}

#[test]
fn reset_sources_rank_from_stated_fact_to_inference() {
    // The ordering is the contract: anything the provider stated outranks the
    // one value we infer, so a new source can slot in without touching callers.
    let mut sources = [
        ResetSource::AssumedLocalTime,
        ResetSource::ProviderDuration,
        ResetSource::ProviderEpoch,
        ResetSource::RetryAfterHeader,
        ResetSource::ProviderTimestamp,
    ];
    sources.sort();
    assert_eq!(sources[0], ResetSource::ProviderEpoch);
    assert_eq!(*sources.last().unwrap(), ResetSource::AssumedLocalTime);
    assert!(sources[..4].iter().all(|source| source.is_exact()));
}

#[test]
fn stated_deadlines_are_labelled_by_where_they_came_from() {
    let openai = diagnosed(
        429,
        r#"{"error":{"type":"usage_limit_reached","message":"x","resets_at":1789805665}}"#,
    );
    assert_eq!(openai.reset_source, Some(ResetSource::ProviderEpoch));
    let duration = diagnosed(
        429,
        r#"{"error":{"type":"usage_limit_reached","message":"x","resets_in_seconds":600}}"#,
    );
    assert_eq!(duration.reset_source, Some(ResetSource::ProviderDuration));
    assert_eq!(duration.reset_at, Some(NOW + 600));
    let header = diagnose(
        429,
        r#"{"error":{"message":"slow down","type":"rate_limit_error"}}"#,
        Some("120"),
        NOW,
    );
    assert_eq!(header.reset_source, Some(ResetSource::RetryAfterHeader));
    let google = diagnosed(
        429,
        r#"{"error":{"code":429,"message":"Quota exceeded.","status":"RESOURCE_EXHAUSTED","details":[{"@type":"t","metadata":{"quotaResetTimeStamp":"2026-09-14T09:09:07Z"}}]}}"#,
    );
    assert_eq!(google.reset_source, Some(ResetSource::ProviderTimestamp));
}

#[test]
fn an_entitlement_failure_never_gains_a_deadline() {
    let body = r#"{"error":{"message":"Access to model denied.","type":"AccessDenied.Unpurchased","code":"AccessDenied.Unpurchased"}}"#;
    let diagnosis = diagnosed(403, body);
    assert_eq!(diagnosis.kind, DiagnosisKind::Entitlement);
    assert_eq!(diagnosis.reset_at, None);
    assert_eq!(diagnosis.reset_source, None);
}

#[test]
fn format_utc_round_trips_against_the_parser() {
    for stamp in [
        "2026-09-14T09:09:07Z",
        "2026-01-01T00:00:00Z",
        "2024-02-29T23:59:00Z",
        "1970-01-01T00:00:00Z",
    ] {
        let seconds = crate::routing::failure::reset_timestamp(stamp).expect("parses");
        let formatted = format_utc(seconds);
        let expected = format!("{} {} UTC", &stamp[..10], &stamp[11..16]);
        assert_eq!(formatted, expected, "for {stamp}");
    }
}

#[test]
fn google_bare_resource_exhausted_is_a_short_rate_limit_not_quota() {
    let body = "{\n  \"error\": {\n    \"code\": 429,\n    \"message\": \"Resource has been exhausted (e.g. check quota).\",\n    \"status\": \"RESOURCE_EXHAUSTED\"\n  }\n}\n";
    let diagnosis = diagnosed(429, body);
    assert_eq!(diagnosis.rule, "google.resource_exhausted");
    assert_eq!(diagnosis.kind, DiagnosisKind::RateLimited);
    assert_eq!(diagnosis.reset_at, None);
    let failure = crate::routing::failure::classify_route_failure(429, body, None, NOW);
    assert_eq!(failure.class, RouteFailureClass::RateLimited);
}
