//! Explicit session isolation, independent of prompt-cache affinity.
use crate::*;

#[cfg(test)]
mod tests;

pub(crate) const HEADER: &str = "x-mantice-session-id";

#[derive(Clone)]
pub(crate) struct SessionScope(String);

impl SessionScope {
    /// Only admitted API-token identities are supported. Anonymous, admin and
    /// browser-cookie admission currently have no stable principal here.
    #[cfg(test)]
    pub(crate) fn from_request(
        request: &HttpRequest,
        token_hash: Option<&str>,
        requested_model: &str,
    ) -> Option<Self> {
        Self::assess(request, token_hash, requested_model).ok()
    }

    /// Fixed diagnostic codes only: never return raw header or principal data.
    pub(crate) fn assess(
        request: &HttpRequest,
        token_hash: Option<&str>,
        requested_model: &str,
    ) -> Result<Self, &'static str> {
        let principal = token_hash.filter(|value| !value.is_empty());
        let mut headers = request
            .headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(HEADER));
        let (_, value) = headers.next().ok_or(if principal.is_some() {
            "session_header_missing"
        } else {
            "session_header_and_principal_missing"
        })?;
        // Reject duplicate fields even in a manually constructed request. The
        // HTTP reader combines duplicates with commas, rejected below too.
        if headers.next().is_some() {
            return Err("session_header_invalid");
        }
        let value = value.trim_matches([' ', '\t']);
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        {
            return Err("session_header_invalid");
        }
        let principal = principal.ok_or("session_principal_unavailable")?;
        let identity = object([
            ("version", Json::string("mantice-session-scope-v1")),
            ("model", Json::string(requested_model)),
            ("session", Json::string(value)),
        ]);
        // Keyed hashing prevents the diagnostic digest from becoming a lookup
        // table for low-entropy session IDs. Never emit either input identity.
        Ok(Self(hex_encode(&hmac_sha256(
            principal.as_bytes(),
            identity.encode().as_bytes(),
        ))))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}
