//! Authenticated requests only to the configured OpenAI-compatible API base.
use super::*;

pub(super) struct Client {
    pub(super) base: String,
    headers: Vec<(String, String)>,
    timeout: u64,
}
impl Client {
    pub(super) fn new(config: &ProviderConfig) -> BatchResult<Self> {
        let base = resolved_provider_base_url(config)?
            .trim_end_matches('/')
            .to_string();
        // Provider configuration already names the versioned API root, including
        // Alibaba's compatible-mode path. Do not append a second /v1.
        Self::resume(config, &base)
    }
    pub(super) fn resume(config: &ProviderConfig, base: &str) -> BatchResult<Self> {
        let mut headers = Vec::new();
        apply_provider_auth(config, &mut headers)?;
        Ok(Self {
            base: base.to_string(),
            headers,
            timeout: config.timeout_ms,
        })
    }
    fn request(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: Option<&str>,
    ) -> BatchResult<CurlResponse> {
        let mut headers = self.headers.clone();
        if let Some(content_type) = content_type {
            headers.push(("Content-Type".into(), content_type.into()));
        }
        upstream_http::request(
            method,
            &format!("{}{}", self.base, path),
            &headers,
            body,
            self.timeout,
            15_000,
            // Batch result files may exceed the interactive response ceiling.
            // Parent supplies this retained-body transport policy.
            upstream_http::Limits::batch(),
        )
        .map_err(|error| BatchError::from(error.to_string()))
    }
    pub(super) fn upload(&self, input: &[u8]) -> BatchResult<CurlResponse> {
        let boundary = loop {
            let candidate = resource_id("mantice_batch")?;
            if find_bytes(input, candidate.as_bytes()).is_none() {
                break candidate;
            }
        };
        let mime = format!("multipart/form-data; boundary={boundary}");
        multipart_boundary(&mime)?;
        // There is no shared multipart encoder. These two literal fields are
        // built here; all inference bytes come from the persisted JSONL file.
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\nbatch\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"batch.jsonl\"\r\n\
             Content-Type: application/jsonl\r\n\r\n"
        ).into_bytes();
        body.extend_from_slice(input);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        self.request("POST", "/files", &body, Some(&mime))
    }
    pub(super) fn submit(&self, body: &[u8]) -> BatchResult<CurlResponse> {
        self.request("POST", "/batches", body, Some("application/json"))
    }
    pub(super) fn poll(&self, id: &str) -> BatchResult<CurlResponse> {
        self.request("GET", &format!("/batches/{}", url_encode(id)), &[], None)
    }
    pub(super) fn cancel(&self, id: &str) -> BatchResult<CurlResponse> {
        self.request(
            "POST",
            &format!("/batches/{}/cancel", url_encode(id)),
            &[],
            None,
        )
    }
    pub(super) fn download(&self, id: &str) -> BatchResult<CurlResponse> {
        self.request(
            "GET",
            &format!("/files/{}/content", url_encode(id)),
            &[],
            None,
        )
    }
}
