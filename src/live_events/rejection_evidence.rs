//! Bounded metadata only; this module never decides retry, routing or refusal.
use super::*;

impl LiveEvent {
    pub(super) fn with_rejection_evidence(mut self, response: &crate::CurlResponse) -> Self {
        let wire = response.wire.as_ref();
        let prefix = &response.body[..response.body.len().min(64 * 1024)];
        self.rejection_evidence = object([
            (
                "upstream_http_status",
                wire.map(|w| Json::number(w.status)).unwrap_or(Json::Null),
            ),
            (
                "upstream_request_id",
                Json::string(
                    wire.and_then(|w| w.request_id.as_deref())
                        .unwrap_or_default(),
                ),
            ),
            (
                "request_id_source",
                Json::string(wire.map(|w| w.request_id_source).unwrap_or("unavailable")),
            ),
            (
                "upstream_request_body_bytes",
                wire.map(|w| Json::number(w.request_body_bytes))
                    .unwrap_or(Json::Null),
            ),
            (
                "received_body_bytes",
                wire.map(|w| Json::number(w.received_body_bytes))
                    .unwrap_or(Json::Null),
            ),
            (
                "received_body_hashed_bytes",
                wire.map(|w| Json::number(w.received_body_hashed_bytes))
                    .unwrap_or(Json::Null),
            ),
            (
                "received_body_prefix_sha256",
                wire.map(|w| Json::string(&w.received_body_prefix_sha256))
                    .unwrap_or(Json::Null),
            ),
            (
                "received_error_envelope",
                wire.map(|w| w.received_error_envelope.clone())
                    .unwrap_or(Json::Null),
            ),
            (
                "classified_error_envelope",
                crate::error_envelope_evidence(&response.body),
            ),
            ("classified_body_bytes", Json::number(response.body.len())),
            ("classified_body_hashed_bytes", Json::number(prefix.len())),
            (
                "classified_body_prefix_sha256",
                Json::string(crate::sha256_hex(prefix)),
            ),
        ]);
        self
    }
}
