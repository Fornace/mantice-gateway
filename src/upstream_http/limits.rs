//! HTTP header bounds and optional diagnostic-prefix retention.
use super::*;

pub(crate) fn is_sse_content_type(value: &str) -> bool {
    value
        .split(';')
        .next()
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
}

impl Limits {
    pub fn with_retained_body_bytes(self, bytes: usize) -> Self {
        Self {
            retained_body_bytes: Some(bytes),
            ..self
        }
    }

    pub(crate) fn with_body_limit(self, bytes: usize) -> Self {
        Self {
            body_limit: Some(bytes),
            ..self
        }
    }

    pub(crate) fn relay_sse(self) -> Self {
        Self {
            relay_sse: true,
            ..self
        }
    }

    pub(crate) fn public_download(self) -> Self {
        Self {
            public_download: true,
            ..self
        }
    }

    pub(crate) fn batch() -> Self {
        Self::default()
    }

    pub fn new(header_bytes: usize) -> Self {
        Self {
            header_bytes: header_bytes.clamp(MIN_HEADER_BYTES, MAX_HEADER_BYTES),
            retained_body_bytes: None,
            body_limit: None,
            relay_sse: false,
            public_download: false,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(DEFAULT_HEADER_BYTES)
    }
}
