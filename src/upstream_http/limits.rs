//! HTTP header bounds and optional diagnostic-prefix retention.
use super::*;

impl Limits {
    pub fn with_retained_body_bytes(self, bytes: usize) -> Self {
        Self {
            retained_body_bytes: Some(bytes),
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
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(DEFAULT_HEADER_BYTES)
    }
}
