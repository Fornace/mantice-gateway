use crate::json::Json;

#[derive(Debug, PartialEq)]
pub(crate) struct MultipartPart {
    pub(crate) name: String,
    pub(crate) filename: Option<String>,
    pub(crate) content_type: Option<String>,
    pub(crate) data: Vec<u8>,
}

pub(crate) fn parse_multipart(
    body: &[u8],
    content_type: &str,
) -> Result<Vec<MultipartPart>, String> {
    let boundary = super::multipart_boundary(content_type)?;
    let delimiter = format!("--{boundary}");
    let separator = [b"\r\n".as_slice(), delimiter.as_bytes()].concat();
    let mut parts = Vec::new();
    let mut cursor = super::find_bytes(body, delimiter.as_bytes())
        .ok_or_else(|| "invalid multipart body".to_string())?;
    loop {
        cursor += delimiter.len();
        if body.get(cursor..cursor + 2) == Some(b"--") {
            return Ok(parts);
        }
        if body.get(cursor..cursor + 2) != Some(b"\r\n") {
            return Err("invalid multipart delimiter".to_string());
        }
        let headers_start = cursor + 2;
        let headers_length = super::find_bytes(&body[headers_start..], b"\r\n\r\n")
            .ok_or_else(|| "invalid multipart headers".to_string())?;
        let headers_end = headers_start + headers_length;
        let content_start = headers_end + 4;
        let content_length = super::find_bytes(&body[content_start..], &separator)
            .ok_or_else(|| "unterminated multipart field".to_string())?;
        let content_end = content_start + content_length;
        let headers = &body[headers_start..headers_end];
        let name = super::multipart_part_name(headers)
            .ok_or_else(|| "multipart part name is required".to_string())?;
        parts.push(MultipartPart {
            name,
            filename: multipart_part_parameter(headers, "filename"),
            content_type: multipart_part_header(headers, "content-type"),
            data: body[content_start..content_end].to_vec(),
        });
        cursor = content_end + 2;
    }
}

pub(crate) fn multipart_part_header(headers: &[u8], wanted: &str) -> Option<String> {
    let headers = std::str::from_utf8(headers).ok()?;
    for line in headers.split("\r\n") {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case(wanted) {
            return Some(value.trim().to_string());
        }
    }
    None
}

pub(crate) fn multipart_part_parameter(headers: &[u8], wanted: &str) -> Option<String> {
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
            if name.trim().eq_ignore_ascii_case(wanted) {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

pub(crate) fn optional_json_number(value: &str) -> Option<Json> {
    value
        .parse::<u64>()
        .ok()
        .map(Json::number)
        .or_else(|| value.parse::<f64>().ok().map(Json::number))
}
