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
