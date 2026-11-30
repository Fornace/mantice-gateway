use super::*;

pub(super) struct Client {
    config: ProviderConfig,
    pub(super) region: String,
    pub(super) control: String,
    pub(super) s3: String,
}
impl Client {
    pub(super) fn new(config: &ProviderConfig) -> BatchResult<Self> {
        if config.auth_kind != "aws_sigv4" {
            return Err("Bedrock native batch requires AWS SigV4 credentials".into());
        }
        let region = setting(config, "region")?;
        let base = resolved_provider_base_url(config)?;
        let control = if credential_string(&config.credential, "batch_control_base_url").is_some() {
            setting(config, "batch_control_base_url")?
        } else {
            base.replacen("bedrock-runtime", "bedrock", 1)
        };
        let s3 = if credential_string(&config.credential, "batch_s3_base_url").is_some() {
            setting(config, "batch_s3_base_url")?
        } else {
            let (host, _) = split_http_url(&base)?;
            let suffix = if host.ends_with(".amazonaws.com.cn") {
                "amazonaws.com.cn"
            } else {
                "amazonaws.com"
            };
            format!("https://s3.{region}.{suffix}")
        };
        Ok(Self {
            config: config.clone(),
            control: control.trim_end_matches('/').into(),
            s3: s3.trim_end_matches('/').into(),
            region,
        })
    }
    pub(super) fn for_job(config: &ProviderConfig, job: &store::Job) -> BatchResult<Self> {
        // Endpoint, signing region and S3 location are immutable submission bindings.
        // Credentials may rotate; changing the provider region must not redirect an old job.
        let mut frozen = config.clone();
        let region = required(&job.meta, "bedrock_region")?.to_string();
        let Json::Object(credential) = &mut frozen.credential else {
            return Err("Bedrock AWS credential is not an object".into());
        };
        credential.insert("region".into(), Json::string(&region));
        Ok(Self {
            config: frozen,
            region,
            control: required(&job.meta, "bedrock_control_base")?.into(),
            s3: required(&job.meta, "bedrock_s3_base")?.into(),
        })
    }
    fn request(
        &self,
        method: &str,
        url: &str,
        body: &[u8],
        service: &str,
        mime: &str,
    ) -> BatchResult<CurlResponse> {
        let mut headers = vec![("Content-Type".into(), mime.into())];
        let mut config = self.config.clone();
        if let Json::Object(credential) = &mut config.credential {
            credential.insert("region".into(), Json::string(&self.region));
        }
        headers.extend(aws_sigv4_headers_for_service(
            &config, method, url, body, service, mime,
        )?);
        upstream_http::request(
            method,
            url,
            &headers,
            body,
            self.config.timeout_ms,
            15_000,
            upstream_http::Limits::batch(),
        )
        .map_err(|error| BatchError::from(error.to_string()))
    }
    pub(super) fn control(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
    ) -> BatchResult<CurlResponse> {
        self.request(
            method,
            &format!("{}{path}", self.control),
            body,
            "bedrock",
            "application/json",
        )
    }
    pub(super) fn put(&self, location: &s3::Location, bytes: &[u8]) -> BatchResult<CurlResponse> {
        self.request(
            "PUT",
            &location.url(&self.s3),
            bytes,
            "s3",
            "application/jsonl",
        )
    }
    pub(super) fn get(&self, location: &s3::Location) -> BatchResult<CurlResponse> {
        self.request(
            "GET",
            &location.url(&self.s3),
            &[],
            "s3",
            "application/json",
        )
    }
    pub(super) fn list(
        &self,
        location: &s3::Location,
        token: Option<&str>,
    ) -> BatchResult<CurlResponse> {
        let mut query = BTreeMap::from([
            ("encoding-type", "url".to_string()),
            ("list-type", "2".to_string()),
            ("prefix", location.key.clone()),
        ]);
        if let Some(token) = token {
            query.insert("continuation-token", token.into());
        }
        let query = query
            .into_iter()
            .map(|(key, value)| format!("{}={}", url_encode(key), url_encode(&value)))
            .collect::<Vec<_>>()
            .join("&");
        let url = format!("{}/{}/?{query}", self.s3, url_encode(&location.bucket));
        self.request("GET", &url, &[], "s3", "application/json")
    }
}

pub(super) fn setting(config: &ProviderConfig, key: &str) -> BatchResult<String> {
    let value = credential_string(&config.credential, key).ok_or_else(|| {
        BatchError::from(format!(
            "Bedrock native batch requires credential key {key}"
        ))
    })?;
    // Reuse the existing env: resolver as well as credential_string's *_env support.
    let value = if value.starts_with("env:") {
        let mut reference = config.clone();
        reference.base_url = value;
        resolved_provider_base_url(&reference)?
    } else {
        value
    };
    if value.is_empty() {
        return Err(format!("Bedrock native batch credential key {key} is empty").into());
    }
    Ok(value)
}
pub(super) fn check(response: &CurlResponse) -> BatchResult<()> {
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "AWS batch HTTP {}: {}",
            response.status,
            String::from_utf8_lossy(&response.body)
        )
        .into());
    }
    Ok(())
}
