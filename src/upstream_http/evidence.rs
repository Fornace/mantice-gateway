//! Small transport provenance, separate from normalized response status/body.
use super::*;

#[derive(PartialEq)]
pub struct WireEvidence {
    pub status: u16,
    /// A transport has normalized a terminal response which must not be retried.
    pub terminal: bool,
    pub request_id: Option<String>,
    pub request_id_source: &'static str,
    pub(crate) upload_url: Option<String>,
    pub(crate) redirect_url: Option<String>,
    pub(crate) request_body_bytes: usize,
    pub received_body_bytes: usize,
    pub received_body_hashed_bytes: usize,
    pub received_body_prefix_sha256: String,
    pub received_body_prefix: Vec<u8>,
    pub body_complete: bool,
    pub received_content_type: String,
    pub final_url: Option<String>,
    pub response_headers: crate::Json,
    pub(crate) received_error_envelope: crate::Json,
}

impl Eq for WireEvidence {}

impl WireEvidence {
    pub fn unavailable() -> Self {
        let mut wire = Self::capture(0, &[], &[], 0);
        wire.received_body_prefix_sha256.clear();
        wire
    }

    pub fn capture(status: u16, headers: &[u8], body: &[u8], request_body_bytes: usize) -> Self {
        let header_id = ["x-request-id", "x-oai-request-id"]
            .iter()
            .find_map(|name| parse_header_value(headers, name).filter(|id| uuid(id)));
        let body_id = || {
            if body.len() > 64 * 1024 {
                return None;
            }
            let value = crate::Json::parse_with_depth_limit(body, 64).ok()?;
            value
                .get("request_id")?
                .as_str()
                .filter(|id| uuid(id))
                .map(str::to_owned)
        };
        let (request_id, source) = if let Some(id) = header_id {
            (Some(id), "final_header")
        } else if let Some(id) = body_id() {
            (Some(id), "top_level_body")
        } else {
            (None, "unavailable")
        };
        Self {
            status,
            terminal: false,
            request_id,
            request_id_source: source,
            upload_url: parse_header_value(headers, "x-goog-upload-url"),
            redirect_url: None,
            request_body_bytes,
            received_body_bytes: body.len(),
            received_body_hashed_bytes: body.len().min(64 * 1024),
            received_body_prefix_sha256: crate::sha256_hex(&body[..body.len().min(64 * 1024)]),
            received_body_prefix: Vec::new(),
            body_complete: false,
            received_content_type: parse_content_type(headers),
            final_url: None,
            response_headers: crate::object(
                [
                    "content-type",
                    "content-length",
                    "x-request-id",
                    "x-oai-request-id",
                    "cf-ray",
                    "server",
                    "date",
                    "allow",
                    "x-openai-proxy-wasm",
                ]
                .into_iter()
                .filter_map(|name| {
                    let value = parse_header_value(headers, name)?;
                    (value.len() <= 256 && value.bytes().all(|b| (32..127).contains(&b)))
                        .then(|| (name, crate::Json::string(value)))
                }),
            ),
            received_error_envelope: crate::error_envelope_evidence(body),
        }
    }
    pub fn retain_image_diagnostics(&mut self, body: &[u8], url: &str) {
        self.received_body_prefix = body[..body.len().min(64 * 1024)].to_vec();
        self.final_url = redacted_url(url);
    }
}

fn redacted_url(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let rest = rest.split(['?', '#']).next()?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = authority.rsplit('@').next()?;
    Some(format!("{scheme}://{host}/{path}"))
}

impl fmt::Debug for WireEvidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WireEvidence")
            .field("status", &self.status)
            .field("request_id", &self.request_id)
            .finish_non_exhaustive()
    }
}

fn uuid(value: &str) -> bool {
    // Deliberately limited to UUID-format IDs. Never log arbitrary header text,
    // error messages, nested request echoes, URLs or credentials as identifiers.
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}
