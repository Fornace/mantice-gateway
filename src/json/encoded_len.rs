//! Size the existing encoding without allocating intermediate strings.
use super::*;

impl Json {
    pub(super) fn encoded_len(&self) -> usize {
        match self {
            Self::Null | Self::Bool(true) => 4,
            Self::Bool(false) => 5,
            Self::Number(value) => value.len(),
            Self::String(value) => quoted_len(value),
            Self::Array(values) => values.iter().fold(
                2_usize.saturating_add(values.len().saturating_sub(1)),
                |size, value| size.saturating_add(value.encoded_len()),
            ),
            Self::Object(fields) => fields.iter().fold(
                2_usize.saturating_add(fields.len().saturating_sub(1)),
                |size, (key, value)| {
                    size.saturating_add(quoted_len(key))
                        .saturating_add(1)
                        .saturating_add(value.encoded_len())
                },
            ),
        }
    }
}

fn quoted_len(value: &str) -> usize {
    // Escaping only expands ASCII bytes. Counting UTF-8 bytes here preserves
    // the byte length of every non-ASCII scalar emitted by write_json.
    value.bytes().fold(2_usize, |size, byte| {
        size.saturating_add(match byte {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' => 2,
            0..=0x1f => 6,
            _ => 1,
        })
    })
}
