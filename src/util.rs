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

/// Cap per inline binary/base64 media payload when estimating text-equivalent
/// input tokens (8,192 bytes ~= 2,048 tokens). Without this cap, a single 3.5 MB
/// PNG encoded as base64 looks like >1.1M text tokens and triggers false
/// context-diet truncation before the request even reaches the provider.
const MEDIA_PAYLOAD_BYTE_CAP: u64 = 8_192;

fn is_base64_data_uri(value: &str) -> bool {
    value.starts_with("data:")
        && value
            .as_bytes()
            .get(..value.len().min(128))
            .is_some_and(|prefix| prefix.windows(8).any(|w| w == b";base64,"))
}

fn is_inline_media_part(fields: &BTreeMap<String, Json>) -> bool {
    if fields.contains_key("inlineData") || fields.contains_key("inline_data") {
        return true;
    }
    matches!(
        fields.get("type").and_then(Json::as_str),
        Some(
            "input_image"
                | "image_url"
                | "image"
                | "input_audio"
                | "audio"
                | "video_url"
                | "video"
                | "input_file"
                | "file"
                | "document"
        )
    )
}

fn estimate_media_payload_bytes(value: &Json, depth: u8) -> u64 {
    match value {
        Json::Null => 4,
        Json::Bool(true) => 4,
        Json::Bool(false) => 5,
        Json::Number(number) => number.len() as u64,
        Json::String(text) => (text.len() as u64).min(MEDIA_PAYLOAD_BYTE_CAP) + 2,
        Json::Array(items) => {
            let mut total = 2u64;
            for item in items {
                total = total.saturating_add(estimate_media_payload_bytes(item, depth) + 1);
            }
            total
        }
        Json::Object(fields) => {
            let mut total = 2u64;
            for (key, val) in fields {
                total = total.saturating_add(key.len() as u64 + 4);
                let val_bytes = if depth < 2 {
                    estimate_media_payload_bytes(val, depth + 1)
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
        Json::String(text) => {
            let bytes = if is_base64_data_uri(text) {
                (text.len() as u64).min(MEDIA_PAYLOAD_BYTE_CAP)
            } else {
                text.len() as u64
            };
            bytes + 2
        }
        Json::Array(items) => {
            let mut total = 2u64;
            for item in items {
                total = total.saturating_add(estimate_json_bytes(item) + 1);
            }
            total
        }
        Json::Object(fields) => {
            if is_inline_media_part(fields) {
                return estimate_media_payload_bytes(value, 0);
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
/// serialized copy and without counting raw base64 media payloads as text.
pub fn estimate_json_tokens(value: &Json) -> u64 {
    estimate_json_bytes(value).div_ceil(4).max(1)
}
