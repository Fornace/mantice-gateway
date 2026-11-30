//! The terminal for a request whose non-text content no route would take.

use super::*;

/// Human list of refused kinds: "image", "image and audio", "image, audio and
/// video". Empty only when the refusal carried no classifiable part, in which
/// case the generic wording still has to read correctly.
pub(crate) fn modality_labels(kinds: &BTreeSet<Modality>) -> String {
    let labels: Vec<&str> = kinds.iter().map(|kind| kind.label()).collect();
    match labels.split_last() {
        None => "non-text".to_string(),
        Some((last, [])) => (*last).to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// What the client is told when every route that accepted this request refused
/// its attachments. Three vocabulary boundaries, all load-bearing against the
/// client tables verified in docs/client-error-contract.md:
///
/// - no overflow phrasing, so pi does not compact and retry a request whose
///   size was never the problem;
/// - no bare `429`/`500`-class digit run and none of `rate limit`, `timeout`,
///   `overloaded`, so `isRetryableAssistantError` does not spend three backoff
///   rounds reaching the same answer;
/// - it names the modality and the remedy, because the client's only useful
///   move is to drop the attachment or ask for a model that reads it.
pub(crate) fn unsupported_modality_message(
    requested_model: &str,
    kinds: &str,
    reachable: &[String],
) -> String {
    let remedy = if reachable.is_empty() {
        // Naming nothing beats naming a model that is quota-dead, forbidden to
        // this caller, or part of the chain that just refused: a suggestion
        // that fails is two dead ends, not one.
        format!("Retry with text only, or send this request to a model that reads {kinds}.")
    } else {
        format!(
            "Retry with text only, or send this request to a model that reads {kinds}: {}.",
            reachable.join(", ")
        )
    };
    format!(
        "{kinds} input is not supported by {requested_model}: every route that \
accepted this request refused its non-text content. {remedy}"
    )
}

/// 400, not 5xx: the routes answered, and status-keyed client retry would loop
/// a 5xx forever to reach the same refusal. The upstream's own wording is kept
/// as evidence rather than as the whole message -- a provider dialect like
/// z.ai's `1210` is precise and completely unclassifiable.
pub(crate) fn unsupported_modality_error(
    requested_model: &str,
    attempted_routes: u64,
    upstream_evidence: &str,
    kinds: &str,
    reachable: &[String],
) -> HttpResponse {
    let mut details = vec![
        ("modality", Json::string(kinds)),
        ("retryable", Json::Bool(false)),
        ("attempted_routes", Json::number(attempted_routes)),
    ];
    if !reachable.is_empty() {
        details.push((
            "models_reading_modality",
            Json::Array(reachable.iter().map(Json::string).collect()),
        ));
    }
    let bounded: String = upstream_evidence.chars().take(240).collect();
    if !bounded.is_empty() {
        details.push(("last_upstream_error", Json::string(bounded)));
    }
    contract_error(
        400,
        unsupported_modality_message(requested_model, kinds, reachable),
        "invalid_request_error",
        "unsupported_content_modality",
        Some(object(details)),
    )
}
