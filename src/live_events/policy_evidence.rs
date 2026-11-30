//! Diagnostic evidence only: this module never determines retry or refusal.

use super::*;

impl LiveEvent {
    pub(super) fn with_policy_evidence(mut self, body: &[u8]) -> Self {
        let evidence = crate::moderation_code_evidence(body);
        self.policy_evidence = evidence.label();
        self.policy_error_code = evidence.recognized_code().unwrap_or_default();
        self
    }
}
