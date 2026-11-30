use super::*;

const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
const IMAGES: &str = "TypeSafe-Danger-Zone-Images";
const LONG_CONTEXT: &str = "TypeSafe-Danger-Zone-Long-Context";

/// Only these two caller opt-ins can cross the System One boundary.
pub(crate) fn client_headers(request: &HttpRequest) -> Result<Vec<(String, String)>, String> {
    let mut headers = Vec::new();
    for name in [IMAGES, LONG_CONTEXT] {
        if let Some(value) = request.headers.get(&name.to_ascii_lowercase()) {
            if value != "true" {
                return Err(format!(
                    "{name} must be true when supplied; omit it to disable"
                ));
            }
            headers.push((name.to_string(), value.clone()));
        }
    }
    Ok(headers)
}

pub(crate) fn parse_request(request: &HttpRequest) -> Result<Json, String> {
    if request.body.len() > MAX_REQUEST_BYTES {
        return Err("systemone request exceeds TypeSafe's 32 MiB body limit".into());
    }
    let headers = client_headers(request)?;
    let multipart = request.headers.get("content-type").filter(|value| {
        value
            .to_ascii_lowercase()
            .starts_with("multipart/form-data")
    });
    let parts = multipart
        .map(|content_type| crate::multipart::parse_multipart(&request.body, content_type))
        .transpose()?;
    let bytes = if let Some(parts) = &parts {
        let first = parts
            .first()
            .filter(|part| part.name == "request")
            .ok_or("first multipart part must be named request and contain the JSON body")?;
        if first.content_type.as_deref().is_none_or(|value| {
            !value
                .split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        }) {
            return Err("multipart request part must have Content-Type application/json".into());
        }
        let mut names = BTreeSet::new();
        for part in parts {
            if part.name.is_empty() || !names.insert(&part.name) {
                return Err("multipart part names must be nonempty and unique".into());
            }
        }
        first.data.as_slice()
    } else {
        request.body.as_slice()
    };
    let value = Json::parse(bytes).map_err(|error| format!("invalid JSON: {error}"))?;
    request::validate_structure(&value)?;
    assets::validate(&value, parts.as_deref())?;
    if value.get("assets").is_some() && !headers.iter().any(|(name, _)| name == IMAGES) {
        return Err(format!(
            "image assets and box questions require {IMAGES}: true"
        ));
    }
    Ok(value)
}

pub(crate) fn forward_headers(prepared: &mut PreparedRequest, headers: &[(String, String)]) {
    // Deployment/adapter headers must not globally enable experimental features.
    prepared.headers.retain(|(name, _)| {
        !name.eq_ignore_ascii_case(IMAGES) && !name.eq_ignore_ascii_case(LONG_CONTEXT)
    });
    prepared.headers.extend_from_slice(headers);
}

/// Keep all multipart image bytes and framing intact, replacing only request JSON.
pub(crate) fn wrap_multipart(
    prepared: &mut PreparedRequest,
    raw: &[u8],
    content_type: &str,
) -> Result<(), String> {
    let boundary = crate::multipart::multipart_boundary(content_type)?;
    let (start, end) = crate::multipart::multipart_field_range(raw, &boundary, "request")?
        .ok_or("multipart request part is required")?;
    let size = raw.len() - (end - start) + prepared.body.len();
    if size > MAX_REQUEST_BYTES {
        return Err("prepared systemone multipart request exceeds 32 MiB".into());
    }
    let mut body = Vec::with_capacity(size);
    body.extend_from_slice(&raw[..start]);
    body.extend_from_slice(&prepared.body);
    body.extend_from_slice(&raw[end..]);
    prepared.body = body;
    prepared
        .headers
        .retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
    prepared
        .headers
        .push(("Content-Type".into(), content_type.into()));
    Ok(())
}

pub(super) fn prepared_json(prepared: &PreparedRequest) -> Result<Json, String> {
    let content_type = prepared
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.as_str())
        .unwrap_or("application/json");
    let bytes = if content_type
        .to_ascii_lowercase()
        .starts_with("multipart/form-data")
    {
        let boundary = crate::multipart::multipart_boundary(content_type)?;
        let (start, end) =
            crate::multipart::multipart_field_range(&prepared.body, &boundary, "request")?
                .ok_or("prepared systemone request part is missing")?;
        &prepared.body[start..end]
    } else {
        &prepared.body
    };
    Json::parse(bytes).map_err(|error| format!("invalid prepared systemone request: {error}"))
}
