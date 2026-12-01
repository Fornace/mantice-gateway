use super::*;

#[derive(Clone)]
pub(super) struct Endpoint {
    pub url: String,
    pub token: String,
    pub remote: bool,
}

impl Endpoint {
    pub fn new(url: &str, token: &str, remote: bool) -> Result<Self, String> {
        let url = repo::endpoint(url)?.into();
        if token.len() > 4096 || token.bytes().any(|b| !b.is_ascii_graphic()) {
            return Err("invalid plugin authentication token".into());
        }
        Ok(Self {
            url,
            token: token.into(),
            remote,
        })
    }

    pub fn headers(&self) -> Vec<(String, String)> {
        let mut headers = Vec::new();
        if !self.token.is_empty() {
            headers.push(("X-Mantice-Plugin-Secret".into(), self.token.clone()));
            if self.remote {
                headers.push(("Authorization".into(), format!("Bearer {}", self.token)));
            }
        }
        headers
    }

    pub fn request(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        content_type: &str,
        limits: UpstreamHttpLimits,
        timeout: u64,
    ) -> Result<CurlResponse, String> {
        let mut headers = self.headers();
        if !content_type.is_empty() {
            headers.push(("Content-Type".into(), content_type.into()));
        }
        curl_request(
            method,
            &format!("{}{path}", self.url),
            &headers,
            body,
            timeout,
            timeout.min(2_000),
            limits.with_body_limit(repo::MANIFEST_LIMIT),
        )
        .map_err(|_| "plugin server request failed".into())
    }

    pub fn json(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        limits: UpstreamHttpLimits,
        timeout: u64,
    ) -> Result<(u16, Json), String> {
        let reply = self.request(method, path, body, "application/json", limits, timeout)?;
        let value = Json::parse(&reply.body).map_err(|_| {
            format!(
                "plugin server returned invalid JSON (HTTP {})",
                reply.status
            )
        })?;
        Ok((reply.status, value))
    }

    pub fn healthy(&self, limits: UpstreamHttpLimits, timeout: u64) -> bool {
        self.request("GET", "/healthz", &[], "", limits, timeout)
            .is_ok_and(|r| good(r.status))
    }

    pub fn manifest(&self, limits: UpstreamHttpLimits, timeout: u64) -> Result<Json, String> {
        let (status, manifest) = self.json("GET", "/v1/manifest", &[], limits, timeout)?;
        if !good(status) {
            return Err(format!("plugin manifest returned HTTP {status}"));
        }
        repo::validate_manifest(&manifest, false)?;
        Ok(manifest)
    }
}

pub(super) fn good(status: u16) -> bool {
    (200..300).contains(&status)
}

pub(super) fn download_json(url: &str, limits: UpstreamHttpLimits) -> Result<Json, String> {
    Json::parse(&download(url, limits, repo::MANIFEST_LIMIT)?)
}

pub(super) fn download(
    url: &str,
    limits: UpstreamHttpLimits,
    max: usize,
) -> Result<Vec<u8>, String> {
    repo::http_url(url)?;
    let reply = curl_request(
        "GET",
        url,
        &[],
        &[],
        60_000,
        3_000,
        limits.with_body_limit(max).public_download(),
    )
    .map_err(|e| format!("plugin download failed: {e}"))?;
    if !good(reply.status) {
        return Err(format!("plugin download returned HTTP {}", reply.status));
    }
    Ok(reply.body)
}

pub(super) fn account(config: &ProviderConfig) -> Result<Json, String> {
    Ok(object([
        ("providerId", Json::string(&config.id)),
        ("providerType", Json::string(&config.kind)),
        ("baseUrl", Json::string(resolved_provider_base_url(config)?)),
        ("credentials", config.credential.clone()),
    ]))
}

pub(super) fn discover(
    endpoint: &Endpoint,
    config: &ProviderConfig,
    limits: UpstreamHttpLimits,
) -> Result<Vec<DiscoveredModel>, String> {
    let (status, response) = endpoint.json(
        "POST",
        "/v1/models",
        account(config)?.encode().as_bytes(),
        limits,
        10_000,
    )?;
    if !good(status) {
        return Err(format!("plugin model discovery returned HTTP {status}"));
    }
    let rows = response
        .as_array()
        .or_else(|| response.get("models").and_then(Json::as_array))
        .ok_or("missing plugin models array")?;
    rows.iter()
        .map(|value| {
            let id = value.as_str().unwrap_or_else(|| text(value, "id"));
            if id.is_empty() {
                return Err("plugin model ID is required".into());
            }
            Ok(DiscoveredModel {
                id: id.into(),
                reasoning: value.get("reasoning").cloned(),
            })
        })
        .collect()
}

pub(super) fn refresh(
    endpoint: &Endpoint,
    config: &mut ProviderConfig,
    limits: UpstreamHttpLimits,
) -> Result<(), String> {
    let (status, value) = endpoint.json(
        "POST",
        "/v1/auth/refresh",
        account(config)?.encode().as_bytes(),
        limits,
        10_000,
    )?;
    if !good(status) {
        return Err(format!("plugin credential refresh returned HTTP {status}"));
    }
    config.credential = value
        .get("credentials")
        .filter(|value| value.as_object().is_some())
        .cloned()
        .ok_or("missing refreshed plugin credentials")?;
    Ok(())
}
