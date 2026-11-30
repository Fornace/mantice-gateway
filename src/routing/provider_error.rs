//! Map a raw upstream error body to a structured, renderable diagnosis.
//!
//! Every vendor rule below is keyed on a body this gateway has actually
//! observed in production; each carries the recorded shape in a comment and a
//! unit test. Anything unrecognised degrades to generic envelope extraction and
//! then to the HTTP status, so a new provider yields a thinner explanation,
//! never an invented one.
//!
//! Deadline trust: an epoch integer, an RFC 3339 `Z` stamp, or a duration are
//! machine facts and become `reset_at`. A provider wall-clock string with no
//! timezone (Z.AI code 1310) stays verbatim in `reset_hint` and never becomes a
//! deadline, because the clock it refers to is undefined.

use crate::*;

mod envelope;
mod google;
mod text;

use super::failure::retry_after_timestamp;
use envelope::from_status;
use google::is_google;
use text::{
    after_marker, bounded, first_url, format_utc, naive_local_timestamp, scalar_string,
    window_scope,
};

/// Where a reset deadline came from, most trustworthy first. The ordering IS
/// the contract: when a body yields several, the lowest variant wins, and a new
/// source slots in at its trust level without any caller changing. Everything
/// above `AssumedLocalTime` is a fact the provider stated in a machine form;
/// `AssumedLocalTime` is the one inference we make, and it is labelled as such
/// all the way to the UI so it is never mistaken for a promise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ResetSource {
    /// An absolute epoch second the provider sent (OpenAI `resets_at`).
    ProviderEpoch,
    /// An absolute RFC 3339 `Z` stamp (Google `quotaResetTimeStamp`).
    ProviderTimestamp,
    /// A duration the provider sent (`retryDelay`, `quotaResetDelay`).
    ProviderDuration,
    /// An RFC 9110 `Retry-After` header.
    RetryAfterHeader,
    /// A wall clock with no timezone (Z.AI 1310), read in our local zone.
    AssumedLocalTime,
}

impl ResetSource {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ProviderEpoch => "provider_epoch",
            Self::ProviderTimestamp => "provider_timestamp",
            Self::ProviderDuration => "provider_duration",
            Self::RetryAfterHeader => "retry_after_header",
            Self::AssumedLocalTime => "assumed_local_time",
        }
    }

    /// False only for a deadline we inferred rather than were told.
    pub(crate) fn is_exact(self) -> bool {
        self != Self::AssumedLocalTime
    }
}

/// Offset applied to a provider wall clock that carries no timezone.
/// `MANTICE_LOCAL_UTC_OFFSET_SECONDS`, default +02:00 -- our time.
pub(crate) fn local_utc_offset() -> i64 {
    static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| {
        std::env::var("MANTICE_LOCAL_UTC_OFFSET_SECONDS")
            .ok()
            .and_then(|value| value.trim().parse::<i64>().ok())
            .filter(|offset| offset.abs() <= 18 * 3_600)
            .unwrap_or(2 * 3_600)
    })
}

const MAX_BYTES: usize = 64 * 1024;
const MAX_MESSAGE_CHARS: usize = 400;
const MAX_SUMMARY_CHARS: usize = 240;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DiagnosisKind {
    /// A billing or plan allowance is spent. Retrying cannot fix it.
    QuotaExhausted,
    /// A short-window throttle. Waiting the stated delay is the fix.
    RateLimited,
    /// Authenticated, but not entitled to this model or product.
    Entitlement,
    /// The credential itself is rejected.
    Authentication,
    /// The upstream refused the request as malformed or oversized.
    BadRequest,
    /// The upstream failed on its own side.
    ServerError,
    /// No HTTP response arrived at all.
    Transport,
    #[default]
    Unknown,
}

impl DiagnosisKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::QuotaExhausted => "quota_exhausted",
            Self::RateLimited => "rate_limited",
            Self::Entitlement => "entitlement",
            Self::Authentication => "authentication",
            Self::BadRequest => "bad_request",
            Self::ServerError => "server_error",
            Self::Transport => "transport",
            Self::Unknown => "unknown",
        }
    }

    /// What a human or an agent should do. Never a retry instruction for
    /// something a retry cannot change.
    pub(crate) fn action(self) -> &'static str {
        match self {
            Self::QuotaExhausted => "wait_for_reset",
            Self::RateLimited | Self::ServerError | Self::Transport => "retry",
            Self::Entitlement => "fix_entitlement",
            Self::Authentication => "fix_credential",
            Self::BadRequest => "fix_request",
            Self::Unknown => "investigate",
        }
    }

    fn retryable(self) -> bool {
        matches!(
            self,
            Self::RateLimited | Self::ServerError | Self::Transport
        )
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ProviderDiagnosis {
    pub(crate) kind: DiagnosisKind,
    /// Envelope family that parsed: google_rpc, openai, anthropic, bare, none.
    pub(crate) envelope: &'static str,
    /// Which observed shape matched, so rule coverage can be audited.
    pub(crate) rule: &'static str,
    pub(crate) code: Option<String>,
    pub(crate) status_text: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) summary: String,
    pub(crate) scope: Option<String>,
    pub(crate) plan: Option<String>,
    pub(crate) reset_at: Option<u64>,
    pub(crate) reset_source: Option<ResetSource>,
    pub(crate) reset_hint: Option<String>,
    pub(crate) help_url: Option<String>,
}

impl ProviderDiagnosis {
    pub(crate) fn retryable(&self) -> bool {
        self.kind.retryable()
    }

    /// The public shape. Consumers key on `kind`, `action` and `reset_at`;
    /// `summary` is the one line a human should read.
    pub(crate) fn to_json(&self, now: u64) -> Json {
        let mut fields = vec![
            ("kind", Json::string(self.kind.as_str())),
            ("summary", Json::string(&self.summary)),
            ("action", Json::string(self.kind.action())),
            ("retryable", Json::Bool(self.retryable())),
            ("envelope", Json::string(self.envelope)),
            ("rule", Json::string(self.rule)),
        ];
        for (key, value) in [
            ("provider_code", &self.code),
            ("provider_status", &self.status_text),
            ("provider_message", &self.message),
            ("scope", &self.scope),
            ("plan", &self.plan),
            ("reset_hint", &self.reset_hint),
            ("help_url", &self.help_url),
        ] {
            fields.push((key, value.clone().map(Json::string).unwrap_or(Json::Null)));
        }
        fields.push((
            "reset_at",
            self.reset_at.map(Json::number).unwrap_or(Json::Null),
        ));
        fields.push((
            "reset_source",
            self.reset_source
                .map(|source| Json::string(source.as_str()))
                .unwrap_or(Json::Null),
        ));
        fields.push((
            "reset_exact",
            self.reset_source
                .map(|source| Json::Bool(source.is_exact()))
                .unwrap_or(Json::Null),
        ));
        fields.push((
            "reset_in_seconds",
            self.reset_at
                .map(|reset| Json::number(reset.saturating_sub(now)))
                .unwrap_or(Json::Null),
        ));
        object(fields)
    }
}

/// Classify one upstream failure. `status` 0 means no HTTP response arrived.
pub(crate) fn diagnose(
    status: u16,
    body: &str,
    retry_after: Option<&str>,
    now: u64,
) -> ProviderDiagnosis {
    let parsed = (body.len() <= MAX_BYTES)
        .then(|| Json::parse_with_depth_limit(body.as_bytes(), 64).ok())
        .flatten();
    let mut diagnosis = match parsed.as_ref() {
        Some(value) if is_google(value).is_some() => google::classify(value, status, now),
        Some(value) => envelope::classify(value, status, now),
        None => ProviderDiagnosis {
            envelope: "none",
            rule: "unparsed",
            ..Default::default()
        },
    };
    if status == 0 {
        diagnosis.kind = DiagnosisKind::Transport;
    } else if diagnosis.kind == DiagnosisKind::Unknown {
        diagnosis.kind = from_status(status);
    }
    if diagnosis.reset_at.is_none()
        && let Some(reset) = retry_after
            .and_then(|value| retry_after_timestamp(value, now))
            .filter(|reset| *reset > now)
    {
        diagnosis.reset_at = Some(reset);
        diagnosis.reset_source = Some(ResetSource::RetryAfterHeader);
    }
    // Last resort: a wall clock the provider gave without a timezone. Read in
    // our local zone so the wait is a countdown rather than a sentence nobody
    // can act on, and flagged inexact so nothing treats it as a promise.
    if diagnosis.reset_at.is_none()
        && let Some(reset) = diagnosis
            .reset_hint
            .as_deref()
            .and_then(|hint| naive_local_timestamp(hint, local_utc_offset()))
            .filter(|reset| *reset > now)
    {
        diagnosis.reset_at = Some(reset);
        diagnosis.reset_source = Some(ResetSource::AssumedLocalTime);
    }
    diagnosis.summary = summarize(&diagnosis, status);
    diagnosis
}

/// The shared-route failure class this diagnosis proves. `None` leaves the
/// status-based classification in charge.
pub(crate) fn implied_class(diagnosis: &ProviderDiagnosis) -> Option<RouteFailureClass> {
    match diagnosis.kind {
        DiagnosisKind::QuotaExhausted => Some(RouteFailureClass::QuotaExhausted),
        DiagnosisKind::Entitlement => Some(RouteFailureClass::Entitlement),
        _ => None,
    }
}

// -------------------------------------------------------------------- summary

fn summarize(diagnosis: &ProviderDiagnosis, status: u16) -> String {
    let mut summary = match diagnosis.kind {
        DiagnosisKind::QuotaExhausted => match diagnosis.scope.as_deref() {
            Some(scope) => format!("Out of quota ({scope})"),
            None => "Out of quota".to_string(),
        },
        DiagnosisKind::RateLimited => "Rate limited".to_string(),
        DiagnosisKind::Entitlement => "Account not entitled to this model".to_string(),
        DiagnosisKind::Authentication => "Credential rejected".to_string(),
        DiagnosisKind::BadRequest => "Upstream rejected the request".to_string(),
        DiagnosisKind::ServerError => "Upstream server error".to_string(),
        DiagnosisKind::Transport => "No response from upstream".to_string(),
        DiagnosisKind::Unknown => "Unclassified upstream failure".to_string(),
    };
    if let Some(plan) = &diagnosis.plan {
        summary.push_str(&format!(" on plan {plan}"));
    }
    if status != 0 {
        summary.push_str(&format!(" · HTTP {status}"));
    }
    match (diagnosis.reset_at, diagnosis.reset_hint.as_deref()) {
        (Some(reset), _) => {
            let exact = diagnosis.reset_source.is_none_or(ResetSource::is_exact);
            let prefix = if exact { "back at" } else { "back at about" };
            summary.push_str(&format!(" · {prefix} {}", format_utc(reset)));
            if !exact {
                summary.push_str(" (provider gave no timezone)");
            }
        }
        (None, Some(hint)) => {
            summary.push_str(&format!(" · provider says {hint}, no timezone given"));
        }
        (None, None) if diagnosis.kind == DiagnosisKind::QuotaExhausted => {
            summary.push_str(" · no reset time given");
        }
        _ => {}
    }
    summary.chars().take(MAX_SUMMARY_CHARS).collect()
}

/// Resolve a timezone-less provider stamp exactly as `diagnose` does, so a
/// contract test can assert the deadline without duplicating the zone maths.
#[cfg(test)]
pub(crate) fn provider_error_reset_for_test(stamp: &str) -> u64 {
    naive_local_timestamp(stamp, local_utc_offset()).expect("parses")
}

#[cfg(test)]
mod tests;
