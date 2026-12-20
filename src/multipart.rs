mod data_url;
mod parse;

pub use data_url::base64_encode;
pub(crate) use data_url::*;
pub(crate) use parse::*;

pub fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        Some(0)
    } else {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }
}

pub fn multipart_boundary(content_type: &str) -> Result<String, String> {
    let mut values = content_type.split(';');
    if !values
        .next()
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("multipart/form-data"))
    {
        return Err("content type must be multipart/form-data".to_string());
    }
    for parameter in values {
        let Some((name, value)) = parameter.split_once('=') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("boundary") {
            let boundary = value.trim().trim_matches('"');
            if boundary.is_empty() || boundary.bytes().any(|byte| !(0x20..0x7f).contains(&byte)) {
                return Err("invalid multipart boundary".to_string());
            }
            return Ok(boundary.to_string());
        }
    }
    Err("multipart boundary is required".to_string())
}

pub fn multipart_model(body: &[u8], content_type: &str) -> Result<String, String> {
    let (start, end) = multipart_field_range(body, &multipart_boundary(content_type)?, "model")?
        .ok_or_else(|| "multipart model field is required".to_string())?;
    let model = std::str::from_utf8(&body[start..end])
        .map_err(|_| "multipart model field must be UTF-8".to_string())?
        .trim();
    if model.is_empty() {
        return Err("multipart model field is required".to_string());
    }
    Ok(model.to_string())
}

pub fn rewrite_multipart_model(
    body: &[u8],
    content_type: &str,
    model: &str,
) -> Result<Vec<u8>, String> {
    let (start, end) = multipart_field_range(body, &multipart_boundary(content_type)?, "model")?
        .ok_or_else(|| "multipart model field is required".to_string())?;
    let mut rewritten = Vec::with_capacity(body.len() + model.len().saturating_sub(end - start));
    rewritten.extend_from_slice(&body[..start]);
    rewritten.extend_from_slice(model.as_bytes());
    rewritten.extend_from_slice(&body[end..]);
    Ok(rewritten)
}

/// Append form-data text fields that the caller did not already supply, right
/// before the closing multipart terminator. Walks parts structurally so binary
/// payloads cannot confuse boundary matching.
pub fn inject_missing_multipart_fields(
    body: &[u8],
    content_type: &str,
    defaults: &[(String, String)],
) -> Result<Vec<u8>, String> {
    if defaults.is_empty() {
        return Ok(body.to_vec());
    }
    let boundary = multipart_boundary(content_type)?;
    let delimiter = format!("--{boundary}").into_bytes();
    let separator = [b"\r\n".as_slice(), delimiter.as_slice()].concat();
    let mut cursor =
        find_bytes(body, &delimiter).ok_or_else(|| "invalid multipart body".to_string())?;
    let mut present = std::collections::BTreeSet::new();
    let closing_pos = loop {
        let delimiter_start = cursor;
        cursor += delimiter.len();
        if body.get(cursor..cursor + 2) == Some(b"--") {
            break delimiter_start;
        }
        if body.get(cursor..cursor + 2) != Some(b"\r\n") {
            return Err("invalid multipart delimiter".to_string());
        }
        let headers_start = cursor + 2;
        let headers_length = find_bytes(&body[headers_start..], b"\r\n\r\n")
            .ok_or_else(|| "invalid multipart headers".to_string())?;
        let headers_end = headers_start + headers_length;
        if let Some(name) = multipart_part_name(&body[headers_start..headers_end]) {
            present.insert(name);
        }
        let content_start = headers_end + 4;
        let content_length = find_bytes(&body[content_start..], &separator)
            .ok_or_else(|| "unterminated multipart field".to_string())?;
        cursor = content_start + content_length + 2;
    };
    let mut extra = Vec::new();
    for (name, value) in defaults {
        if present.contains(name) {
            continue;
        }
        if name.is_empty() || name.bytes().any(|b| b == b'"' || b == b'\r' || b == b'\n') {
            return Err(format!("invalid multipart default field name {name:?}"));
        }
        if find_bytes(value.as_bytes(), &delimiter).is_some() {
            return Err(format!("multipart default {name} contains boundary"));
        }
        extra.extend_from_slice(&delimiter);
        extra.extend_from_slice(b"\r\nContent-Disposition: form-data; name=\"");
        extra.extend_from_slice(name.as_bytes());
        extra.extend_from_slice(b"\"\r\n\r\n");
        extra.extend_from_slice(value.as_bytes());
        extra.extend_from_slice(b"\r\n");
    }
    if extra.is_empty() {
        return Ok(body.to_vec());
    }
    let mut out = Vec::with_capacity(body.len() + extra.len());
    out.extend_from_slice(&body[..closing_pos]);
    out.extend_from_slice(&extra);
    out.extend_from_slice(&body[closing_pos..]);
    Ok(out)
}

pub fn multipart_field_range(
    body: &[u8],
    boundary: &str,
    field: &str,
) -> Result<Option<(usize, usize)>, String> {
    let delimiter = format!("--{boundary}").into_bytes();
    let separator = [b"\r\n".as_slice(), delimiter.as_slice()].concat();
    let mut cursor =
        find_bytes(body, &delimiter).ok_or_else(|| "invalid multipart body".to_string())?;
    loop {
        cursor += delimiter.len();
        if body.get(cursor..cursor + 2) == Some(b"--") {
            return Ok(None);
        }
        if body.get(cursor..cursor + 2) != Some(b"\r\n") {
            return Err("invalid multipart delimiter".to_string());
        }
        let headers_start = cursor + 2;
        let headers_length = find_bytes(&body[headers_start..], b"\r\n\r\n")
            .ok_or_else(|| "invalid multipart headers".to_string())?;
        let headers_end = headers_start + headers_length;
        let content_start = headers_end + 4;
        let content_length = find_bytes(&body[content_start..], &separator)
            .ok_or_else(|| "unterminated multipart field".to_string())?;
        let content_end = content_start + content_length;
        if multipart_part_name(&body[headers_start..headers_end]).as_deref() == Some(field) {
            return Ok(Some((content_start, content_end)));
        }
        cursor = content_end + 2;
    }
}

pub fn multipart_part_name(headers: &[u8]) -> Option<String> {
    let headers = std::str::from_utf8(headers).ok()?;
    for line in headers.split("\r\n") {
        let (name, value) = line.split_once(':')?;
        if !name.trim().eq_ignore_ascii_case("content-disposition") {
            continue;
        }
        for parameter in value.split(';').skip(1) {
            let Some((name, value)) = parameter.split_once('=') else {
                continue;
            };
            if name.trim().eq_ignore_ascii_case("name") {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}
