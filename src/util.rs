use crate::*;

pub fn env_flag(name: &str, default: bool) -> bool {
    env::var(name)
        .ok()
        .map(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(default)
}
pub fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}
pub fn env_usize(name: &str, default: usize) -> usize {
    env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(default)
}
pub fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn url_encode(value: &str) -> String {
    let mut output = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(byte as char);
        } else {
            output.push_str(&format!("%{byte:02X}"));
        }
    }
    output
}

pub fn round_usd(value: f64) -> f64 {
    (value * 1_000_000_000_000.0).round() / 1_000_000_000_000.0
}

#[repr(C)]
pub struct CTime {
    pub tm_sec: c_int,
    pub tm_min: c_int,
    pub tm_hour: c_int,
    pub tm_mday: c_int,
    pub tm_mon: c_int,
    pub tm_year: c_int,
    pub tm_wday: c_int,
    pub tm_yday: c_int,
    pub tm_isdst: c_int,
    pub tm_gmtoff: c_long,
    pub tm_zone: *const c_char,
}

unsafe extern "C" {
    fn time(timer: *mut i64) -> i64;
    fn gmtime_r(timer: *const i64, result: *mut CTime) -> *mut CTime;
}

pub fn utc_timestamp() -> (String, String) {
    let mut raw = unsafe { std::mem::zeroed::<CTime>() };
    let timestamp = unsafe { time(ptr::null_mut()) };
    unsafe { gmtime_r(&timestamp, &mut raw) };
    let date = format!(
        "{:04}{:02}{:02}",
        raw.tm_year + 1900,
        raw.tm_mon + 1,
        raw.tm_mday
    );
    let full = format!(
        "{}T{:02}{:02}{:02}Z",
        date, raw.tm_hour, raw.tm_min, raw.tm_sec
    );
    (date, full)
}

pub fn format_unix_seconds(timestamp: u64) -> String {
    let mut raw = unsafe { std::mem::zeroed::<CTime>() };
    let timestamp = timestamp as i64;
    unsafe { gmtime_r(&timestamp, &mut raw) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        raw.tm_year + 1900,
        raw.tm_mon + 1,
        raw.tm_mday,
        raw.tm_hour,
        raw.tm_min
    )
}

pub fn estimate_tokens(bytes: &[u8]) -> u64 {
    (bytes.len() as u64).div_ceil(4).max(1)
}

/// Cap per inline image binary/base64 payload when estimating text-equivalent
/// input tokens (8,192 bytes ~= 2,048 tokens). Providers tokenize images by
/// tile/resolution rather than raw base64 length; counting a 3.5 MB base64 PNG
/// as >1.1M text tokens triggers false context-diet wipes before upstream sees
/// the request.
const IMAGE_PAYLOAD_BYTE_CAP: u64 = 8_192;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaPartKind {
    Image,
    TextFile,
    BinaryDocumentOrAv,
}

fn part_mime_type(fields: &BTreeMap<String, Json>) -> Option<&str> {
    for key in ["mimeType", "mime_type", "media_type"] {
        if let Some(m) = fields.get(key).and_then(Json::as_str) {
            return Some(m);
        }
    }
    for container in ["source", "inlineData", "inline_data", "file"] {
        if let Some(Json::Object(inner)) = fields.get(container) {
            for key in ["mimeType", "mime_type", "media_type"] {
                if let Some(m) = inner.get(key).and_then(Json::as_str) {
                    return Some(m);
                }
            }
        }
    }
    for key in ["image_url", "url", "file_data"] {
        if let Some(s) = fields.get(key).and_then(Json::as_str)
            && let Some(rest) = s.strip_prefix("data:")
            && let Some(mime) = rest.split([';', ',']).next()
        {
            return Some(mime);
        }
    }
    None
}

fn is_text_mime(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    lower.starts_with("text/")
        || matches!(
            lower.as_str(),
            "application/json" | "application/xml" | "application/javascript" | "image/svg+xml"
        )
}

fn classify_inline_media_part(fields: &BTreeMap<String, Json>) -> Option<MediaPartKind> {
    if fields.contains_key("inlineData") || fields.contains_key("inline_data") {
        let mime = part_mime_type(fields).unwrap_or_default();
        if mime.eq_ignore_ascii_case("image/svg+xml") || is_text_mime(mime) {
            return Some(MediaPartKind::TextFile);
        }
        if mime.to_ascii_lowercase().starts_with("image/") {
            return Some(MediaPartKind::Image);
        }
        return Some(MediaPartKind::BinaryDocumentOrAv);
    }
    let kind = fields.get("type").and_then(Json::as_str)?;
    match kind {
        "input_image" | "image_url" | "image" | "image_generation_call" => {
            Some(MediaPartKind::Image)
        }
        "input_audio" | "audio" | "video_url" | "video" | "input_file" | "file" | "document" => {
            if part_mime_type(fields).is_some_and(is_text_mime) {
                Some(MediaPartKind::TextFile)
            } else {
                Some(MediaPartKind::BinaryDocumentOrAv)
            }
        }
        _ => None,
    }
}

fn is_media_payload_key(key: &str) -> bool {
    matches!(
        key,
        "image_url"
            | "url"
            | "data"
            | "file_data"
            | "file_url"
            | "result"
            | "audio_url"
            | "video_url"
            | "source"
            | "inlineData"
            | "inline_data"
            | "input_audio"
            | "file"
    )
}

fn estimate_media_string_bytes(text: &str, kind: MediaPartKind) -> u64 {
    let len = text.len() as u64;
    let effective = match kind {
        MediaPartKind::Image => len.min(IMAGE_PAYLOAD_BYTE_CAP),
        MediaPartKind::TextFile => (len.saturating_mul(3)) / 4,
        MediaPartKind::BinaryDocumentOrAv => (len / 16).max(len.min(IMAGE_PAYLOAD_BYTE_CAP)),
    };
    effective + 2
}

fn estimate_media_part_bytes(value: &Json, kind: MediaPartKind, depth: u8) -> u64 {
    match value {
        Json::Null => 4,
        Json::Bool(true) => 4,
        Json::Bool(false) => 5,
        Json::Number(number) => number.len() as u64,
        Json::String(text) => estimate_media_string_bytes(text, kind),
        Json::Array(items) => {
            let mut total = 2u64;
            for item in items {
                total = total.saturating_add(estimate_media_part_bytes(item, kind, depth) + 1);
            }
            total
        }
        Json::Object(fields) => {
            let mut total = 2u64;
            for (key, val) in fields {
                total = total.saturating_add(key.len() as u64 + 4);
                let val_bytes = if depth < 2 && is_media_payload_key(key) {
                    estimate_media_part_bytes(val, kind, depth + 1)
                } else {
                    estimate_json_bytes(val)
                };
                total = total.saturating_add(val_bytes);
            }
            total
        }
    }
}

fn estimate_json_bytes(value: &Json) -> u64 {
    match value {
        Json::Null => 4,
        Json::Bool(true) => 4,
        Json::Bool(false) => 5,
        Json::Number(number) => number.len() as u64,
        Json::String(text) => text.len() as u64 + 2,
        Json::Array(items) => {
            let mut total = 2u64;
            for item in items {
                total = total.saturating_add(estimate_json_bytes(item) + 1);
            }
            total
        }
        Json::Object(fields) => {
            if let Some(kind) = classify_inline_media_part(fields) {
                return estimate_media_part_bytes(value, kind, 0);
            }
            let mut total = 2u64;
            for (key, val) in fields {
                total = total
                    .saturating_add(key.len() as u64 + 4)
                    .saturating_add(estimate_json_bytes(val));
            }
            total
        }
    }
}

/// Estimate input tokens directly from a parsed JSON body without allocating a
/// serialized copy and without counting raw inline media payloads as text.
pub fn estimate_json_tokens(value: &Json) -> u64 {
    estimate_json_bytes(value).div_ceil(4).max(1)
}
