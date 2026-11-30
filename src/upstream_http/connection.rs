//! Own each worker's curl cache and preserve bounded connection failure evidence.
use super::*;

pub(super) struct Handle(pub(super) *mut Curl);

impl Handle {
    pub(super) fn new() -> Self {
        Self(unsafe { curl_easy_init() })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                // Callback data belongs to the completed stack frame.
                curl_easy_reset(self.0);
                curl_easy_cleanup(self.0);
            };
        }
    }
}

pub(super) unsafe fn diagnostics(handle: *mut Curl, connect_timeout_ms: u64) -> String {
    let timing = |info| {
        let mut value = 0_i64;
        let status = unsafe { curl_easy_getinfo(handle, info, &mut value) };
        if status == CURLE_OK {
            value.to_string()
        } else {
            "unknown".into()
        }
    };
    let mut connects = 0 as c_long;
    let connects_status =
        unsafe { curl_easy_getinfo(handle, CURLINFO_NUM_CONNECTS, &mut connects) };
    let connects = if connects_status == CURLE_OK {
        connects.to_string()
    } else {
        "unknown".into()
    };
    let mut primary_ip: *mut c_char = ptr::null_mut();
    let ip_status = unsafe { curl_easy_getinfo(handle, CURLINFO_PRIMARY_IP, &mut primary_ip) };
    let ip = if ip_status == CURLE_OK && !primary_ip.is_null() {
        unsafe { CStr::from_ptr(primary_ip) }
            .to_str()
            .ok()
            .and_then(|value| value.parse::<std::net::IpAddr>().ok())
            .map(|value| value.to_string())
            .unwrap_or_else(|| "unavailable".into())
    } else {
        "unavailable".into()
    };
    format!(
        "connect_timeout_ms={connect_timeout_ms}, dns_us={}, tcp_us={}, tls_us={}, new_connections={connects}, primary_ip={ip}",
        timing(CURLINFO_NAMELOOKUP_TIME_T),
        timing(CURLINFO_CONNECT_TIME_T),
        timing(CURLINFO_APPCONNECT_TIME_T)
    )
}
