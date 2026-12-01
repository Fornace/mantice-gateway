use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_void};
use std::fmt;
use std::ptr;

mod connection;
mod evidence;
mod limits;
pub(crate) use limits::is_sse_content_type;
mod parsing;
pub use evidence::WireEvidence;
mod progress;
mod request;
mod stream;
mod transport_evidence;
use parsing::{parse_content_type, parse_header_value, parse_status};
use request::request_impl;
pub use transport_evidence::TransportEvidence;

const CURL_GLOBAL_ALL: c_long = 3;
const CURLE_OK: c_int = 0;
const CURLE_WRITE_ERROR: c_int = 23;
const CURLOPT_WRITEDATA: c_int = 10001;
const CURLOPT_ERRORBUFFER: c_int = 10010;
const CURLOPT_URL: c_int = 10002;
const CURLOPT_POSTFIELDS: c_int = 10015;
const CURLOPT_HTTPHEADER: c_int = 10023;
const CURLOPT_HEADERDATA: c_int = 10029;
const CURLOPT_CUSTOMREQUEST: c_int = 10036;
const CURLOPT_FOLLOWLOCATION: c_int = 52;
const CURLOPT_REDIR_PROTOCOLS: c_int = 182;
const CURLOPT_POSTFIELDSIZE: c_int = 60;
const CURLOPT_MAXREDIRS: c_int = 68;
const CURLOPT_NOSIGNAL: c_int = 99;
const CURLOPT_ACCEPT_ENCODING: c_int = 10102;
const CURLOPT_TIMEOUT_MS: c_int = 155;
const CURLOPT_CONNECTTIMEOUT_MS: c_int = 156;
const CURLOPT_WRITEFUNCTION: c_int = 20011;
const CURLOPT_HEADERFUNCTION: c_int = 20079;
const CURLOPT_NOPROGRESS: c_int = 43;
const CURLOPT_XFERINFODATA: c_int = 10057;
const CURLOPT_XFERINFOFUNCTION: c_int = 20219;
const CURLOPT_SUPPRESS_CONNECT_HEADERS: c_int = 265;
const CURLINFO_EFFECTIVE_URL: c_int = 0x100001;
const CURLINFO_RESPONSE_CODE: c_int = 0x200002;
const CURLINFO_SIZE_UPLOAD_T: c_int = 0x600007;
const CURLINFO_SIZE_DOWNLOAD_T: c_int = 0x600008;
const CURLINFO_NAMELOOKUP_TIME_T: c_int = 0x600033;
const CURLINFO_CONNECT_TIME_T: c_int = 0x600034;
const CURLINFO_APPCONNECT_TIME_T: c_int = 0x600038;
const CURLINFO_NUM_CONNECTS: c_int = 0x20001a;
const CURLINFO_PRIMARY_IP: c_int = 0x100020;
const CURL_ERROR_SIZE: usize = 256;

pub const DEFAULT_HEADER_BYTES: usize = 128 * 1024;
pub const MIN_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_HEADER_BYTES: usize = 1024 * 1024;
pub const ERROR_BODY_PREFIX_CHARS: usize = 2_048;

#[repr(C)]
struct Curl {
    _private: [u8; 0],
}

#[repr(C)]
struct CurlSlist {
    data: *mut c_char,
    next: *mut CurlSlist,
}

#[cfg_attr(
    target_os = "linux",
    link(name = "libcurl.so.4", kind = "dylib", modifiers = "+verbatim")
)]
#[cfg_attr(not(target_os = "linux"), link(name = "curl", kind = "dylib"))]
unsafe extern "C" {
    fn curl_global_init(flags: c_long) -> c_int;
    fn curl_easy_init() -> *mut Curl;
    fn curl_easy_reset(handle: *mut Curl);
    fn curl_easy_cleanup(handle: *mut Curl);
    fn curl_easy_setopt(handle: *mut Curl, option: c_int, ...) -> c_int;
    fn curl_easy_perform(handle: *mut Curl) -> c_int;
    fn curl_easy_getinfo(handle: *mut Curl, info: c_int, ...) -> c_int;
    fn curl_easy_strerror(code: c_int) -> *const c_char;
    fn curl_slist_append(list: *mut CurlSlist, value: *const c_char) -> *mut CurlSlist;
    fn curl_slist_free_all(list: *mut CurlSlist);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    header_bytes: usize,
    // None retains the complete body; image consumers retain provenance only.
    retained_body_bytes: Option<usize>,
    body_limit: Option<usize>,
    /// A protocol consumer owns successful SSE; retain only non-SSE replies.
    relay_sse: bool,
    public_download: bool,
}

pub enum StreamEvent {
    Headers { status: u16, content_type: String },
    Data(Vec<u8>),
    KeepAlive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamControl {
    Continue,
    Complete,
    Abort,
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub retry_after: Option<String>,
    pub wire: Option<WireEvidence>,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportPhase {
    Connect,
    Response,
}

impl TransportPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Response => "response",
        }
    }

    pub fn is_route_health_evidence(self) -> bool {
        self == Self::Connect
    }
}

fn transport_phase(
    uploaded_bytes: i64,
    downloaded_bytes: i64,
    header_bytes: usize,
) -> TransportPhase {
    if uploaded_bytes > 0 || downloaded_bytes > 0 || header_bytes > 0 {
        TransportPhase::Response
    } else {
        TransportPhase::Connect
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Observed {
        error: Box<Error>,
        wire: Box<WireEvidence>,
    },
    HeadersTooLarge {
        limit: usize,
    },
    AllocationFailed,
    Transport {
        code: c_int,
        message: String,
        phase: TransportPhase,
        evidence: Option<Box<TransportEvidence>>,
    },
    InvalidRequest(String),
    ClientWrite,
    DeploymentInterrupted {
        upstream_started: Option<bool>,
    },
}

impl Error {
    pub fn code(&self) -> c_int {
        match self {
            Self::Observed { error, .. } => error.code(),
            Self::HeadersTooLarge { .. } | Self::AllocationFailed => CURLE_WRITE_ERROR,
            Self::Transport { code, .. } => *code,
            Self::InvalidRequest(_) => -1,
            Self::ClientWrite => CURLE_WRITE_ERROR,
            Self::DeploymentInterrupted { .. } => 42,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Observed { error, .. } => fmt::Display::fmt(error, formatter),
            Self::HeadersTooLarge { limit } => {
                write!(
                    formatter,
                    "HeadersTooLarge: upstream headers exceeded {limit} bytes"
                )
            }
            Self::AllocationFailed => formatter
                .write_str("AllocationFailed: upstream receive buffer could not reserve memory"),
            Self::Transport { message, .. } => formatter.write_str(message),
            Self::InvalidRequest(message) => formatter.write_str(message),
            Self::ClientWrite => formatter.write_str("client stream write failed"),
            Self::DeploymentInterrupted { .. } => formatter.write_str(
                "deployment_interrupted: gateway retirement interrupted the request; retry on the active generation",
            ),
        }
    }
}

struct ReceiveBuffer {
    bytes: Vec<u8>,
    limit: Option<usize>,
    retained: Option<usize>,
    received: usize,
    exceeded: bool,
    allocation_failed: bool,
}

impl ReceiveBuffer {
    fn new(limit: Option<usize>) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
            retained: None,
            received: 0,
            exceeded: false,
            allocation_failed: false,
        }
    }

    fn push(&mut self, bytes: &[u8]) -> bool {
        self.push_with(bytes, |buffer, additional| {
            buffer.try_reserve_exact(additional).is_ok()
        })
    }

    fn push_with(
        &mut self,
        bytes: &[u8],
        reserve: impl FnOnce(&mut Vec<u8>, usize) -> bool,
    ) -> bool {
        let Some(total) = self.received.checked_add(bytes.len()) else {
            self.allocation_failed = true;
            return false;
        };
        self.received = total;
        if self.limit.is_some_and(|limit| total > limit) {
            self.exceeded = true;
            return false;
        }
        let bytes = &bytes[..self.retained.map_or(bytes.len(), |retained| {
            bytes.len().min(retained.saturating_sub(self.bytes.len()))
        })];
        if !reserve(&mut self.bytes, bytes.len()) {
            self.allocation_failed = true;
            return false;
        }
        self.bytes.extend_from_slice(bytes);
        true
    }
}

struct HeaderList(*mut CurlSlist);

impl Drop for HeaderList {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { curl_slist_free_all(self.0) };
        }
    }
}

thread_local! {
    static CURL_HANDLE: RefCell<connection::Handle> = RefCell::new(connection::Handle::new());
}

unsafe extern "C" fn receive_write(
    data: *mut c_char,
    size: usize,
    count: usize,
    user: *mut c_void,
) -> usize {
    if data.is_null() || user.is_null() {
        return 0;
    }
    let Some(length) = size.checked_mul(count) else {
        unsafe { &mut *user.cast::<ReceiveBuffer>() }.allocation_failed = true;
        return 0;
    };
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), length) };
    if unsafe { &mut *user.cast::<ReceiveBuffer>() }.push(bytes) {
        length
    } else {
        0
    }
}

fn receive_error(body: &ReceiveBuffer, headers: &ReceiveBuffer) -> Option<Error> {
    if body.allocation_failed || headers.allocation_failed {
        Some(Error::AllocationFailed)
    } else if body.exceeded {
        Some(Error::InvalidRequest(format!(
            "upstream body exceeded {} bytes",
            body.limit.unwrap_or_default()
        )))
    } else if headers.exceeded {
        Some(Error::HeadersTooLarge {
            limit: headers.limit.expect("header buffer limit"),
        })
    } else {
        None
    }
}

pub fn global_init() -> Result<(), String> {
    (unsafe { curl_global_init(CURL_GLOBAL_ALL) } == CURLE_OK)
        .then_some(())
        .ok_or_else(|| "libcurl initialization failed".to_string())
}

pub fn request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout_ms: u64,
    connect_timeout_ms: u64,
    limits: Limits,
) -> Result<Response, Error> {
    request_impl(
        method,
        url,
        headers,
        body,
        timeout_ms,
        connect_timeout_ms,
        limits,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn request_stream(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout_ms: u64,
    connect_timeout_ms: u64,
    limits: Limits,
    sink: &mut dyn FnMut(StreamEvent) -> StreamControl,
) -> Result<Response, Error> {
    request_impl(
        method,
        url,
        headers,
        body,
        timeout_ms,
        connect_timeout_ms,
        limits,
        Some(sink),
    )
}

/// Buffer a response without committing client headers, while checking the client sink.
#[allow(clippy::too_many_arguments)]
pub fn request_with_probe(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout_ms: u64,
    connect_timeout_ms: u64,
    limits: Limits,
    probe: &mut dyn FnMut() -> bool,
) -> Result<Response, Error> {
    if !probe() {
        return Err(Error::ClientWrite);
    }
    request_stream(
        method,
        url,
        headers,
        body,
        timeout_ms,
        connect_timeout_ms,
        limits,
        &mut |_| {
            if probe() {
                StreamControl::Continue
            } else {
                StreamControl::Abort
            }
        },
    )
}

pub use parsing::error_body_prefix;
