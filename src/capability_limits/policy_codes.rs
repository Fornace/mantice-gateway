//! Exact documented error-envelope codes, independent of message language.

use crate::*;

pub(crate) enum ModerationCodeEvidence {
    ContentPolicyViolation,
    DataInspectionFailed,
    DataInspectionFailedSnake,
    Unknown,
    Missing,
}

impl ModerationCodeEvidence {
    pub(crate) fn recognized_code(&self) -> Option<&'static str> {
        match self {
            Self::ContentPolicyViolation => Some("content_policy_violation"),
            Self::DataInspectionFailed => Some("DataInspectionFailed"),
            Self::DataInspectionFailedSnake => Some("data_inspection_failed"),
            Self::Unknown | Self::Missing => None,
        }
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::ContentPolicyViolation
            | Self::DataInspectionFailed
            | Self::DataInspectionFailedSnake => "recognized_error_code",
            Self::Unknown => "unrecognized_error_code",
            Self::Missing => "message_match_only",
        }
    }
}

pub(crate) fn moderation_code_evidence(body: &[u8]) -> ModerationCodeEvidence {
    // Only inspect error-envelope fields, never nested request/prompt echoes.
    // The nested error code takes precedence over an outer envelope code.
    let parsed = super::error_envelope::parse(body);
    let code = parsed.as_ref().and_then(super::error_envelope::code);
    from_code(code)
}

pub(super) fn from_code(code: Option<&Json>) -> ModerationCodeEvidence {
    match code.and_then(Json::as_str) {
        Some("content_policy_violation") => ModerationCodeEvidence::ContentPolicyViolation,
        Some("DataInspectionFailed") => ModerationCodeEvidence::DataInspectionFailed,
        Some("data_inspection_failed") => ModerationCodeEvidence::DataInspectionFailedSnake,
        _ if code.is_some_and(|value| !matches!(value, Json::Null)) => {
            ModerationCodeEvidence::Unknown
        }
        _ => ModerationCodeEvidence::Missing,
    }
}
