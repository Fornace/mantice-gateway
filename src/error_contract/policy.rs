//! Safe client-visible policy evidence, without echoing provider bodies.

use super::*;

pub(crate) fn content_policy_violation_message(upstream_body: &[u8]) -> String {
    let evidence = moderation_code_evidence(upstream_body);
    match evidence.recognized_code() {
        Some(code) => {
            format!("request rejected by an upstream safety policy (provider code: {code})")
        }
        None => format!(
            "request classified as an upstream safety-policy refusal (evidence: {})",
            evidence.label()
        ),
    }
}

/// Used after every compatible provider has failed. Details describe available
/// evidence, not which input/output content caused rejection or whether it was
/// justified.
pub(crate) fn content_policy_violation_error(upstream_body: &[u8]) -> HttpResponse {
    let evidence = moderation_code_evidence(upstream_body);
    let mut details = vec![
        ("policy_evidence", Json::string(evidence.label())),
        ("retryable", Json::Bool(false)),
    ];
    if let Some(code) = evidence.recognized_code() {
        details.push(("provider_error_code", Json::string(code)));
    }
    contract_error(
        400,
        content_policy_violation_message(upstream_body),
        "invalid_request_error",
        "content_policy_violation",
        Some(object(details)),
    )
}
