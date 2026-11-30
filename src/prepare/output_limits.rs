use crate::*;

/// Output-cap request keys accepted across client shapes, in precedence order.
pub(crate) const OUTPUT_CAP_KEYS: [&str; 3] =
    ["max_tokens", "max_output_tokens", "max_completion_tokens"];

/// Provider-native and canonical spellings a deployment must never inject.
const DEPLOYED_CAP_KEYS: [&str; 5] = [
    "max_tokens",
    "max_output_tokens",
    "max_completion_tokens",
    "maxOutputTokens",
    "maxTokens",
];

/// Thinking token budgets: reasoning type/effort is operator policy, a token
/// budget is an output cap and is never gateway-injected.
const THINKING_BUDGET_KEYS: [&str; 2] = ["budget_tokens", "thinkingBudget"];

/// The positive output cap the caller explicitly requested, if any. Zero is
/// not a cap: optional-cap APIs treat it as invalid (Z.ai documents
/// `1 <= x <= 131072`) or degenerate, so it resolves as absent and the field
/// is omitted rather than forwarded.
pub fn requested_output_cap(body: &Json) -> Option<u64> {
    OUTPUT_CAP_KEYS.iter().find_map(|key| {
        body.get(key)
            .and_then(Json::as_u64)
            .filter(|value| *value > 0)
    })
}

/// Anthropic's Messages API is the one mandatory-cap API in the fleet:
/// `max_tokens` is a required body field (official SDK:
/// `max_tokens: Required[int]`; minimum 0, where 0 is the documented
/// cache-prewarm form a direct caller may send explicitly). A request naming
/// no positive cap falls back to the model's documented output limit, bound
/// only to trusted per-model metadata: the learned inventory card, or the
/// builtin card of an explicitly known Anthropic (`claude-*`) family. The
/// generic builtin catch-all never supplies a value: an unknown model fails
/// loudly here instead of inventing a default like 1024/4096.
pub(crate) fn anthropic_required_max_tokens(body: &Json, model: &str) -> Result<u64, String> {
    if let Some(cap) = requested_output_cap(body) {
        return Ok(cap);
    }
    if let Some(card) = inventory_card(model)
        && let Some(limit) = card_limit(&card, "max_output_tokens")
    {
        return Ok(limit);
    }
    // A family-wide builtin is insufficient: Anthropic model maxima differ.
    // Require exact-model discovered metadata rather than the generic 64k card.
    Err(format!(
        "Anthropic max_tokens is required and no documented output limit is known for {model}"
    ))
}

/// True when a key is an output cap or thinking budget that deployment params
/// or model-card defaults must never inject into a request body.
pub(crate) fn is_deployed_cap_key(key: &str) -> bool {
    DEPLOYED_CAP_KEYS.contains(&key) || THINKING_BUDGET_KEYS.contains(&key)
}

/// Sanitize optional budgets while preserving valid legacy enabled-thinking
/// objects. Legacy Anthropic requires enabled+budget as a pair; dropping the
/// toggle would silently disable reasoning, and dropping only its budget would
/// create an invalid request. Explicit paired policy is a protocol exception.
/// No such budget pair exists in the live registry audited for this migration.
pub(crate) fn sanitize_deployed_reasoning(key: &str, value: &Json) -> Option<Json> {
    let Json::Object(fields) = value else {
        return Some(value.clone());
    };
    if key == "thinking" && fields.get("type").and_then(Json::as_str) == Some("enabled") {
        return Some(value.clone());
    }
    let mut kept = fields.clone();
    for key in THINKING_BUDGET_KEYS {
        kept.remove(key);
    }
    Some(Json::Object(kept))
}

/// Remove zero-valued optional output caps from a passthrough body so a
/// degenerate zero is never forwarded where the API documents a positive
/// range. Positive caller caps are untouched.
pub(crate) fn strip_zero_output_caps(body: &mut Json) {
    let Json::Object(fields) = body else {
        return;
    };
    for key in OUTPUT_CAP_KEYS {
        if fields.get(key).and_then(Json::as_u64) == Some(0) {
            fields.remove(key);
        }
    }
}
