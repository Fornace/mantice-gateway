use super::*;

/// Multipart uploads become data URLs before dispatch. Preserve payloads,
/// declared MIME and incoming array order. No remote fetch or MIME invention.
pub(super) fn image_parts(
    shape: ClientShape,
    prompt: &str,
    body: &Json,
) -> Result<Vec<Json>, String> {
    let mut parts = vec![object([("text", Json::string(prompt))])];
    if let Some(images) = body.get("image_urls") {
        let images = images.as_array().ok_or("image_urls must be an array")?;
        if images.len() > 14 {
            return Err("Gemini images support at most 14 reference images".into());
        }
        for (index, image) in images.iter().enumerate() {
            let image = image.as_str().ok_or("image_urls entries must be strings")?;
            let image = media_url_value(image)?;
            let (mime, data) = image
                .strip_prefix("data:")
                .and_then(|value| value.split_once(";base64,"))
                .ok_or("Gemini references require multipart uploads or base64 data URLs, not remote URLs")?;
            if !contract::REFERENCE_MIMES.contains(&mime) {
                return Err(format!(
                    "unsupported Gemini reference MIME at index {index}: {mime}"
                ));
            }
            validate_base64(data).map_err(|error| format!("Gemini reference {index}: {error}"))?;
            parts.push(object([(
                "inlineData",
                object([
                    ("mimeType", Json::string(mime)),
                    ("data", Json::string(data)),
                ]),
            )]));
        }
    }
    if shape == ClientShape::ImageEdit && parts.len() == 1 {
        return Err("Gemini image edit requires a reference image".into());
    }
    Ok(parts)
}

// Validate standard canonical base64 without copying multi-megabyte images.
// File decoding and model recognition remain the provider's responsibility.
pub(super) fn validate_base64(data: &str) -> Result<(), String> {
    let bytes = data.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return Err("image data must be nonempty padded base64".into());
    }
    let padding = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let payload = &bytes[..bytes.len() - padding];
    if payload.iter().any(|byte| sextet(*byte).is_none()) {
        return Err("image data contains invalid base64 characters".into());
    }
    let last = sextet(*payload.last().ok_or("empty base64 image data")?)
        .ok_or("invalid base64 image data")?;
    if (padding == 2 && last & 15 != 0) || (padding == 1 && last & 3 != 0) {
        return Err("image data contains noncanonical base64 padding".into());
    }
    Ok(())
}

fn sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}
