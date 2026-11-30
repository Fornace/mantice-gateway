//! Base64 encoding and data-URL construction for media payloads.
//!
//! fal media endpoints accept JSON bodies containing URLs. Uploaded multipart
//! files become RFC 2397 data URLs so the public OpenAI-style multipart
//! contract keeps working without a separate upload service.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let first = chunk[0] as u32;
        let second = chunk.get(1).copied().unwrap_or(0) as u32;
        let third = chunk.get(2).copied().unwrap_or(0) as u32;
        let value = (first << 16) | (second << 8) | third;
        output.push(ALPHABET[(value >> 18) as usize & 63] as char);
        output.push(ALPHABET[(value >> 12) as usize & 63] as char);
        output.push(if chunk.len() > 1 {
            ALPHABET[(value >> 6) as usize & 63] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            ALPHABET[value as usize & 63] as char
        } else {
            '='
        });
    }
    output
}

pub fn data_url(content_type: &str, data: &[u8]) -> Result<String, String> {
    if content_type.is_empty() {
        return Err("media content type is required".to_string());
    }
    Ok(format!(
        "data:{content_type};base64,{}",
        base64_encode(data)
    ))
}

pub fn media_content_type(part: &crate::multipart::MultipartPart) -> String {
    // Generic octet-stream uploads (curl's default for -F file=@...) say
    // nothing about the bytes; the filename extension is better evidence.
    let declared = part
        .content_type
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "application/octet-stream");
    if let Some(content_type) = declared {
        return content_type.to_string();
    }
    let extension = part
        .filename
        .as_deref()
        .and_then(|filename| filename.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" | "oga" => "audio/ogg",
        "m4a" | "aac" => "audio/aac",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
    .to_string()
}

pub fn media_url_value(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("media URL is required".to_string());
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return Ok(trimmed.to_string());
    }
    if let Some(payload) = trimmed.strip_prefix("data:") {
        let (media_type, _) = payload
            .split_once(";base64,")
            .ok_or_else(|| "data URL must use the form data:<type>;base64,<data>".to_string())?;
        if media_type.is_empty() {
            return Err("data URL must include a media type".to_string());
        }
        return Ok(trimmed.to_string());
    }
    Err("media references must be http, https, or data URLs".to_string())
}
