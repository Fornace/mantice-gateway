//! Native batch HTTP status handling and Gemini File/Batch transport.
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
        let mut headers = vec![("Content-Type".into(), "application/json".into())];
        apply_provider_auth(config, &mut headers)?;
        Ok(Self {
            base,
            headers,
            timeout: config.timeout_ms,
        })
    }
    pub(super) fn request(
        &self,
        method: &str,
        url: &str,
        body: &[u8],
        extra: &[(String, String)],
    ) -> BatchResult<CurlResponse> {
        // A resumable URL conveys write authority. Never send credentials to another origin.
        if !url.starts_with(&format!("{}/", self.base)) {
            return Err("Gemini operation URL is outside configured provider origin"
                .to_string()
                .into());
        }
        let mut headers = self.headers.clone();
        headers.extend_from_slice(extra);
        upstream_http::request(
            method,
            url,
            &headers,
            body,
            self.timeout,
            15_000,
            upstream_http::Limits::batch(),
        )
        .map_err(|error| BatchError::from(error.to_string()))
    }
    pub(super) fn upload(&self, input: &[u8], name: &str) -> BatchResult<Json> {
        let start = self.request(
            "POST",
            &format!("{}/upload/v1beta/files", self.base),
            object([("file", object([("display_name", Json::string(name))]))])
                .encode()
                .as_bytes(),
            &[
                ("X-Goog-Upload-Protocol".into(), "resumable".into()),
                ("X-Goog-Upload-Command".into(), "start".into()),
                (
                    "X-Goog-Upload-Header-Content-Length".into(),
                    input.len().to_string(),
                ),
                (
                    "X-Goog-Upload-Header-Content-Type".into(),
                    "application/jsonl".into(),
                ),
            ],
        )?;
        check(&start)?;
        let url = start
            .wire
            .as_ref()
            .and_then(|wire| wire.upload_url.as_deref())
            .ok_or_else(|| {
                BatchError::from("upload start omitted x-goog-upload-url".to_string())
            })?;
        let uploaded = self.request(
            "POST",
            url,
            input,
            &[
                ("X-Goog-Upload-Offset".into(), "0".into()),
                ("X-Goog-Upload-Command".into(), "upload, finalize".into()),
            ],
        )?;
        check(&uploaded)?;
        Json::parse(&uploaded.body).map_err(Into::into)
    }
    pub(super) fn submit(
        &self,
        model: &str,
        name: &str,
        file: &str,
        embeddings: bool,
    ) -> BatchResult<CurlResponse> {
        self.request(
            "POST",
            &format!(
                "{}/v1beta/models/{}:{}",
                self.base,
                url_encode(model),
                if embeddings {
                    "asyncBatchEmbedContent"
                } else {
                    "batchGenerateContent"
                }
            ),
            object([(
                "batch",
                object([
                    ("display_name", Json::string(name)),
                    ("input_config", object([("file_name", Json::string(file))])),
                ]),
            )])
            .encode()
            .as_bytes(),
            &[],
        )
    }
    pub(super) fn poll(&self, name: &str) -> BatchResult<CurlResponse> {
        self.request("GET", &format!("{}/v1beta/{name}", self.base), &[], &[])
    }
    pub(super) fn cancel(&self, name: &str) -> BatchResult<CurlResponse> {
        self.request(
            "POST",
            &format!("{}/v1beta/{name}:cancel", self.base),
            &[],
            &[],
        )
    }
    pub(super) fn download(&self, file: &str) -> BatchResult<CurlResponse> {
        self.request(
            "GET",
            &format!("{}/download/v1beta/{file}:download?alt=media", self.base),
            &[],
            &[],
        )
    }
}
pub(super) fn check(response: &CurlResponse) -> BatchResult<()> {
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "HTTP {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        )
        .into());
    }
    Ok(())
}
