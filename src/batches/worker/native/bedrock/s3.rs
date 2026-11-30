use super::*;

pub(super) struct Location {
    pub(super) bucket: String,
    pub(super) key: String,
}
impl Location {
    pub(super) fn parse(uri: &str) -> BatchResult<Self> {
        let rest = uri
            .strip_prefix("s3://")
            .ok_or("Bedrock batch location must be an s3:// URI")?;
        let (bucket, key) = rest.split_once('/').unwrap_or((rest, ""));
        if bucket.is_empty() {
            return Err("Bedrock batch S3 location has no bucket".into());
        }
        // Bucket and key syntax are provider-owned. Encode exact key bytes
        // without a gateway character allowlist or path normalization.
        Ok(Self {
            bucket: bucket.into(),
            key: key.into(),
        })
    }
    pub(super) fn child(&self, suffix: &str) -> Self {
        Self {
            bucket: self.bucket.clone(),
            key: if self.key.is_empty() {
                suffix.into()
            } else {
                format!("{}/{suffix}", self.key.trim_end_matches('/'))
            },
        }
    }
    pub(super) fn uri(&self) -> String {
        format!("s3://{}/{}", self.bucket, self.key)
    }
    pub(super) fn url(&self, base: &str) -> String {
        let path = self
            .key
            .split('/')
            .map(url_encode)
            .collect::<Vec<_>>()
            .join("/");
        format!("{base}/{}/{path}", url_encode(&self.bucket))
    }
}
