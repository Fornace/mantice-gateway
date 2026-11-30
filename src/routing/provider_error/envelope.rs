//! OpenAI-shaped, Anthropic-shaped and bare error envelopes.
use super::*;

pub(super) fn classify(value: &Json, status: u16, now: u64) -> ProviderDiagnosis {
    // Anthropic wraps as {"type":"error","error":{...}}; OpenAI-compatible
    // providers use {"error":{...}}; some upstreams return a bare {"message"}.
    let anthropic = value.get("type").and_then(Json::as_str) == Some("error");
    let error = value.get("error").unwrap_or(value);
    let envelope = if anthropic {
        "anthropic"
    } else if value.get("error").is_some() {
        "openai"
    } else if value.get("message").is_some() {
        "bare"
    } else {
        "none"
    };
    let code = error
        .get("code")
        .and_then(scalar_string)
        .or_else(|| error.get("type").and_then(scalar_string));
    let kind_word = error.get("type").and_then(Json::as_str).map(str::to_string);
    let message = error.get("message").and_then(Json::as_str);
    let mut diagnosis = ProviderDiagnosis {
        envelope,
        rule: "generic.envelope",
        code: code.clone(),
        status_text: kind_word.clone(),
        message: bounded(message),
        ..Default::default()
    };
    let text = message.unwrap_or_default().to_ascii_lowercase();
    let code_lower = code.unwrap_or_default().to_ascii_lowercase();
    let type_lower = kind_word.unwrap_or_default().to_ascii_lowercase();

    // Some compatible upstreams report a usage limit with an explicit reset.
    if type_lower == "usage_limit_reached" {
        diagnosis.rule = "openai_plan.usage_limit_reached";
        diagnosis.kind = DiagnosisKind::QuotaExhausted;
        diagnosis.plan = error.get("plan_type").and_then(scalar_string);
        diagnosis.scope = Some("plan".to_string());
        diagnosis.reset_at = error.get("resets_at").and_then(Json::as_u64);
        if diagnosis.reset_at.is_none() {
            diagnosis.reset_at = error
                .get("resets_in_seconds")
                .and_then(Json::as_u64)
                .map(|delay| now.saturating_add(delay));
            diagnosis.reset_source = diagnosis.reset_at.map(|_| ResetSource::ProviderDuration);
        } else {
            diagnosis.reset_source = Some(ResetSource::ProviderEpoch);
        }
        return diagnosis;
    }
    // Observed: Z.AI coding plan 429.
    // {"error":{"code":"1310","message":"Weekly/Monthly Limit Exhausted. Your
    //  limit will reset at 2026-09-17 15:56:16"}}
    // The stamp has no timezone, so it stays a hint, never a deadline.
    if code_lower == "1310" || text.contains("limit exhausted") {
        diagnosis.rule = "zai.limit_exhausted";
        diagnosis.kind = DiagnosisKind::QuotaExhausted;
        diagnosis.scope = window_scope(&text);
        diagnosis.reset_hint = after_marker(message, "will reset at ");
        return diagnosis;
    }
    // Observed: Kimi coding plan 403.
    // {"error":{"message":"You've reached your weekly (7-day) usage limit. Your
    //  quota will reset when the current 7-day window ends. To continue now,
    //  purchase extra usage or upgrade your plan: https://www.kimi.com/...",
    //  "type":"access_terminated_error"}}   (also observed with "5-hour")
    if type_lower == "access_terminated_error" || text.contains("usage limit") {
        diagnosis.rule = "kimi.usage_limit";
        diagnosis.kind = DiagnosisKind::QuotaExhausted;
        diagnosis.scope = window_scope(&text);
        diagnosis.help_url = first_url(message);
        return diagnosis;
    }
    // Observed: Alibaba token plan 429; Meta Muse subscription 429 adds a
    // machine resets_at epoch (usage window resets at ...Z).
    // {"error":{"message":"Your token-plan quota has been exhausted.","id":
    //  "...","type":"insufficient_quota","code":"insufficient_quota"}}
    // {"error":{"code":"rate_limit_exceeded","message":"Subscription quota
    //  exhausted. Your usage window resets at 2026-10-16T12:43:02Z.","param":
    //  null,"resets_at":1792154582,"type":"rate_limit_error"}}
    if code_lower == "insufficient_quota"
        || type_lower == "insufficient_quota"
        || text.contains("quota has been exhausted")
        || text.contains("quota exhausted")
    {
        diagnosis.rule = "openai.insufficient_quota";
        diagnosis.kind = DiagnosisKind::QuotaExhausted;
        diagnosis.scope = text
            .contains("token-plan")
            .then(|| "token plan".to_string());
        diagnosis.reset_at = error.get("resets_at").and_then(Json::as_u64);
        if diagnosis.reset_at.is_none() {
            diagnosis.reset_at = error
                .get("resets_in_seconds")
                .and_then(Json::as_u64)
                .map(|delay| now.saturating_add(delay));
            diagnosis.reset_source = diagnosis.reset_at.map(|_| ResetSource::ProviderDuration);
        } else {
            diagnosis.reset_source = Some(ResetSource::ProviderEpoch);
        }
        return diagnosis;
    }
    // Observed: Alibaba token plan 403.
    // {"error":{"message":"Access to model denied. Please make sure you are
    //  eligible for using the model.","id":"...","type":
    //  "AccessDenied.Unpurchased","code":"AccessDenied.Unpurchased"}}
    if code_lower.starts_with("accessdenied") || type_lower.starts_with("accessdenied") {
        diagnosis.rule = "alibaba.access_denied";
        diagnosis.kind = DiagnosisKind::Entitlement;
        return diagnosis;
    }
    diagnosis.kind = match (code_lower.as_str(), type_lower.as_str()) {
        ("invalid_api_key" | "authentication_error", _) | (_, "authentication_error") => {
            DiagnosisKind::Authentication
        }
        ("permission_error", _) | (_, "permission_error" | "permission_denied") => {
            DiagnosisKind::Entitlement
        }
        ("rate_limit_exceeded", _) | (_, "rate_limit_error") => DiagnosisKind::RateLimited,
        (_, "overloaded_error" | "api_error") => DiagnosisKind::ServerError,
        (_, "invalid_request_error") => DiagnosisKind::BadRequest,
        _ => from_status(status),
    };
    if diagnosis.envelope == "none" {
        diagnosis.rule = "generic.status";
    }
    diagnosis
}

pub(super) fn from_status(status: u16) -> DiagnosisKind {
    match status {
        0 => DiagnosisKind::Transport,
        401 => DiagnosisKind::Authentication,
        402 | 403 => DiagnosisKind::Entitlement,
        408 | 429 => DiagnosisKind::RateLimited,
        500..=599 => DiagnosisKind::ServerError,
        400..=499 => DiagnosisKind::BadRequest,
        _ => DiagnosisKind::Unknown,
    }
}
