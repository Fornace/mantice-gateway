pub fn error_body_prefix(bytes: &[u8]) -> String {
    let byte_limit = super::ERROR_BODY_PREFIX_CHARS.saturating_mul(4);
    String::from_utf8_lossy(&bytes[..bytes.len().min(byte_limit)])
        .chars()
        .take(super::ERROR_BODY_PREFIX_CHARS)
        .collect()
}

pub(super) fn parse_status(headers: &[u8]) -> u16 {
    String::from_utf8_lossy(headers)
        .lines()
        .rev()
        .find_map(|line| {
            line.strip_prefix("HTTP/")?
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

pub(super) fn parse_content_type(headers: &[u8]) -> String {
    parse_header_value(headers, "content-type")
        .unwrap_or_else(|| "application/octet-stream".to_string())
}

pub(super) fn parse_header_value(headers: &[u8], expected: &str) -> Option<String> {
    let text = String::from_utf8_lossy(headers);
    let lines = text.lines().collect::<Vec<_>>();
    let start = lines.iter().rposition(|line| line.starts_with("HTTP/"))? + 1;
    // libcurl also delivers interim/auth/redirect headers and trailers here.
    // Only the final response's header section can govern this response.
    lines[start..]
        .iter()
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .find_map(|line| {
            line.split_once(':').and_then(|(name, value)| {
                name.eq_ignore_ascii_case(expected)
                    .then(|| value.trim().to_string())
            })
        })
}
