//! Original bytes from a failed text transfer. Never a completed response.
use super::*;

#[derive(PartialEq, Eq)]
pub struct TransportEvidence {
    pub(crate) body: Vec<u8>,
    pub(crate) content_type: String,
    pub(crate) wire: WireEvidence,
}

impl TransportEvidence {
    pub(super) fn capture(wire: WireEvidence, body: Vec<u8>) -> Self {
        Self {
            content_type: wire.received_content_type.clone(),
            body,
            wire,
        }
    }

    pub(crate) fn report(&self) -> crate::Json {
        crate::object([
            (
                "body_base64",
                crate::Json::string(crate::base64_encode(&self.body)),
            ),
            (
                "body_sha256",
                crate::Json::string(crate::sha256_hex(&self.body)),
            ),
            ("body_bytes", crate::Json::number(self.body.len())),
            ("content_type", crate::Json::string(&self.content_type)),
            (
                "observed_http_status",
                crate::Json::number(self.wire.status),
            ),
            ("headers", self.wire.response_headers.clone()),
            ("complete", crate::Json::Bool(false)),
        ])
    }
}

impl fmt::Debug for TransportEvidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportEvidence")
            .field("received_body_bytes", &self.body.len())
            .field("content_type", &self.content_type)
            .field("wire", &self.wire)
            .finish_non_exhaustive()
    }
}
