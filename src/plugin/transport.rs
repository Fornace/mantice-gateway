use crate::*;

#[derive(Clone, Copy)]
pub struct PrepareRequest<'a> {
    pub config: &'a ProviderConfig,
    pub shape: ClientShape,
    pub model: &'a str,
    pub body: &'a Json,
    pub session_key: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub struct TransportRequest<'a> {
    pub config: &'a ProviderConfig,
    pub prepared: &'a PreparedRequest,
    pub model: &'a str,
    pub timeout_ms: u64,
    pub connect_timeout_ms: u64,
    pub limits: UpstreamHttpLimits,
}

pub type TransportResult = Result<CurlResponse, upstream_http::Error>;

impl TransportRequest<'_> {
    pub fn streaming(
        self,
        on_chunk: &mut dyn FnMut(upstream_http::StreamEvent) -> upstream_http::StreamControl,
    ) -> TransportResult {
        if let Some(result) = plugin::active_plugin().transport_stream(self, on_chunk) {
            return result;
        }
        upstream_http::request_stream(
            &self.prepared.method,
            &self.prepared.url,
            &self.prepared.headers,
            &self.prepared.body,
            self.timeout_ms,
            self.connect_timeout_ms,
            self.limits,
            on_chunk,
        )
    }

    pub fn buffered(self) -> TransportResult {
        if let Some(result) = plugin::active_plugin().transport(self, &mut || true) {
            return result;
        }
        curl_request(
            &self.prepared.method,
            &self.prepared.url,
            &self.prepared.headers,
            &self.prepared.body,
            self.timeout_ms,
            self.connect_timeout_ms,
            self.limits,
        )
    }

    pub fn with_probe(self, alive: &mut dyn FnMut() -> bool) -> TransportResult {
        if let Some(result) = plugin::active_plugin().transport(self, alive) {
            return result;
        }
        upstream_http::request_with_probe(
            &self.prepared.method,
            &self.prepared.url,
            &self.prepared.headers,
            &self.prepared.body,
            self.timeout_ms,
            self.connect_timeout_ms,
            self.limits,
            alive,
        )
    }
}

pub struct StreamChunk {
    /// Original framing bytes for the downstream commitment gate.
    pub boundary: Vec<u8>,
    /// Translated SSE bytes to deliver.
    pub output: Vec<u8>,
}

pub trait StreamTransform: Send {
    fn push(&mut self, bytes: &[u8]) -> StreamChunk;
    fn finish(&mut self) -> Vec<u8>;
    fn failure_reason(&self) -> Option<&str> {
        None
    }
    fn policy_filtered(&self) -> bool {
        false
    }
}

pub struct AdapterProbe {
    pub passed: bool,
    pub kind: &'static str,
    pub raw: String,
}
