//! Classification and recovery metadata for shared route failures.

use crate::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RouteFailure {
    pub(crate) class: RouteFailureClass,
    pub(crate) recovery_at: Option<u64>,
}

pub(crate) fn request_scoped_upstream_deadline(status: u16, body: &str) -> bool {
    if !matches!(status, 408 | 503 | 504) {
        return false;
    }
    let Ok(value) = Json::parse_with_depth_limit(body.as_bytes(), 64) else {
        return false;
    };
    let Some(error) = value.get("error") else {
        return false;
    };
    let rpc_status = error.get("status").and_then(Json::as_str);
    let message = error.get("message").and_then(Json::as_str);
    rpc_status == Some("DEADLINE_EXCEEDED")
        || (rpc_status == Some("UNAVAILABLE")
            && message == Some("Deadline expired before operation could complete."))
}

pub(crate) fn classify_route_failure(
    status: u16,
    body: &str,
    retry_after: Option<&str>,
    now: u64,
) -> RouteFailure {
    let code = error_code_from_body(body.as_bytes())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let text = error_text_from_body(body.as_bytes()).to_ascii_lowercase();
    let structured = structured_quota(body, now);
    // The vendor rules in `provider_error` recognise the exact bodies observed
    // in production; the wording scan stays as the net for shapes no rule has
    // been written for yet. Either one proving exhaustion is enough.
    let diagnosis = super::provider_error::diagnose(status, body, retry_after, now);
    let implied = super::provider_error::implied_class(&diagnosis);
    let quota_wording = code == "1310"
        || code == "insufficient_quota"
        || text.contains("insufficient_quota")
        || text.contains("quota has been exhausted")
        || text.contains("quota exhausted")
        || text.contains("usage limit")
        || text.contains("limit exhausted")
        || structured.exhausted
        || implied == Some(RouteFailureClass::QuotaExhausted);
    let class = if status == 0 {
        RouteFailureClass::Transport
    } else if matches!(status, 401 | 402 | 403 | 429) && quota_wording {
        RouteFailureClass::QuotaExhausted
    } else if matches!(status, 402 | 403) && implied == Some(RouteFailureClass::Entitlement) {
        // Not a wait: the account is authenticated but not entitled. Keeping
        // this out of the quota class stops it advertising a reset that will
        // never come.
        RouteFailureClass::Entitlement
    } else if matches!(status, 408 | 429) {
        RouteFailureClass::RateLimited
    } else if (500..=599).contains(&status) {
        RouteFailureClass::Upstream5xx
    } else {
        RouteFailureClass::UpstreamOther
    };
    // Z.AI code 1310 currently prints a wall-clock value without a timezone.
    // Keep it as bounded diagnostic evidence in `last_error`, but do not turn
    // it into an absolute recovery promise until the provider documents the
    // timezone or a real reset has established it. A provider Retry-After is
    // independently trustworthy because RFC 9110 defines its clock semantics.
    let header_recovery = retry_after.and_then(|value| retry_after_timestamp(value, now));
    // A documented upstream retry deadline may extend a rate-limit or quota
    // cooldown. A transient server error still has the bounded short cooldown.
    let recovery_at = if class == RouteFailureClass::QuotaExhausted {
        structured
            .recovery_at
            .into_iter()
            .chain(diagnosis.reset_at)
            .chain(header_recovery)
            .max()
    } else if class == RouteFailureClass::RateLimited {
        header_recovery
    } else {
        None
    };
    RouteFailure { class, recovery_at }
}

#[derive(Default)]
struct StructuredQuota {
    exhausted: bool,
    recovery_at: Option<u64>,
}

fn structured_quota(body: &str, now: u64) -> StructuredQuota {
    fn inspect(value: &Json, now: u64, evidence: &mut StructuredQuota) {
        match value {
            Json::Array(values) => values
                .iter()
                .for_each(|value| inspect(value, now, evidence)),
            Json::Object(fields) => {
                for (key, value) in fields {
                    if key == "reason" && value.as_str() == Some("QUOTA_EXHAUSTED") {
                        evidence.exhausted = true;
                    }
                    let candidate = match (key.as_str(), value.as_str()) {
                        ("quotaResetTimeStamp", Some(value)) => {
                            evidence.exhausted = true;
                            reset_timestamp(value)
                        }
                        ("quotaResetDelay", Some(value)) => {
                            evidence.exhausted = true;
                            duration_seconds(value).map(|seconds| now.saturating_add(seconds))
                        }
                        ("retryDelay", Some(value)) => {
                            duration_seconds(value).map(|seconds| now.saturating_add(seconds))
                        }
                        _ => None,
                    };
                    if let Some(candidate) = candidate.filter(|value| *value > now) {
                        evidence.recovery_at =
                            Some(evidence.recovery_at.unwrap_or(candidate).max(candidate));
                    }
                    inspect(value, now, evidence);
                }
            }
            _ => {}
        }
    }
    if body.len() > 65_536 {
        return StructuredQuota::default();
    }
    let Ok(parsed) = Json::parse_with_depth_limit(body.as_bytes(), 64) else {
        return StructuredQuota::default();
    };
    let mut evidence = StructuredQuota::default();
    inspect(&parsed, now, &mut evidence);
    evidence
}

/// Google states delays both as plain seconds (`66683.476302598s`) and as
/// compound units (`18h31m23.476302598s`). Parse both; reject anything else so
/// an unrecognised format never becomes a fabricated deadline.
pub(super) fn duration_seconds(value: &str) -> Option<u64> {
    let mut total = 0.0_f64;
    let mut digits = String::new();
    let mut matched = false;
    for character in value.trim().chars() {
        match character {
            '0'..='9' | '.' => digits.push(character),
            'h' | 'm' | 's' => {
                let amount = digits.parse::<f64>().ok()?;
                digits.clear();
                matched = true;
                total += amount
                    * match character {
                        'h' => 3_600.0,
                        'm' => 60.0,
                        _ => 1.0,
                    };
            }
            _ => return None,
        }
    }
    (matched && digits.is_empty() && total.is_finite() && (0.0..=u64::MAX as f64).contains(&total))
        .then(|| total.ceil() as u64)
}

pub fn reset_timestamp(value: &str) -> Option<u64> {
    let value = value.strip_suffix('Z')?;
    let (date, time) = value.split_once('T')?;
    let mut date = date.split('-');
    let year = date.next()?.parse::<i32>().ok()?;
    let month = date.next()?.parse::<u32>().ok()?;
    let day = date.next()?.parse::<u32>().ok()?;
    if date.next().is_some() {
        return None;
    }
    let time = time.split('.').next()?;
    let (hour, minute, second) = parse_time(time)?;
    unix_timestamp(year, month, day, hour, minute, second)
}

pub(crate) fn retry_after_timestamp(value: &str, now: u64) -> Option<u64> {
    let value = value.trim();
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value
            .parse::<u64>()
            .ok()
            .map(|delay| now.saturating_add(delay));
    }
    let mut fields = value.split_ascii_whitespace();
    let _weekday = fields.next()?.strip_suffix(',')?;
    let day = fields.next()?.parse::<u32>().ok()?;
    let month = month_number(fields.next()?)?;
    let year = fields.next()?.parse::<i32>().ok()?;
    let (hour, minute, second) = parse_time(fields.next()?)?;
    if fields.next()? != "GMT" || fields.next().is_some() {
        return None;
    }
    unix_timestamp(year, month, day, hour, minute, second)
}

fn parse_time(value: &str) -> Option<(u32, u32, u32)> {
    let mut parts = value.split(':');
    let hour = parts.next()?.parse::<u32>().ok()?;
    let minute = parts.next()?.parse::<u32>().ok()?;
    let second = parts.next()?.parse::<u32>().ok()?;
    (parts.next().is_none() && hour < 24 && minute < 60 && second < 60)
        .then_some((hour, minute, second))
}

fn month_number(value: &str) -> Option<u32> {
    Some(match value {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    })
}

pub(super) fn unix_timestamp(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<u64> {
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour >= 24
        || minute >= 60
        || second >= 60
    {
        return None;
    }
    let mut days = 0_u64;
    for current in 1970..year {
        days = days.saturating_add(if leap_year(current) { 366 } else { 365 });
    }
    for current in 1..month {
        days = days.saturating_add(days_in_month(year, current) as u64);
    }
    days = days.saturating_add((day - 1) as u64);
    Some(
        days.saturating_mul(86_400)
            .saturating_add((hour as u64).saturating_mul(3_600))
            .saturating_add((minute as u64).saturating_mul(60))
            .saturating_add(second as u64),
    )
}

pub(super) fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub(super) fn leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}
